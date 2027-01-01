// The realm's DOM is the engine's arena (ext/csim_native, reached through the `__dom` ops) behind
// the bindings these modules define. Capybara's Ruby side dispatches via the realm's steps
// (`@steps.<op>`, engine.js `hostSteps`) at the granularity of Capybara actions (visit / click /
// find / has_? / …), not per DOM op.

import {
  assertInterfacesRegistered,
  brandKey,
  ceEnter,
  ceLeave,
  IntrinsicPromise,
  platformMicrotask,
  promiseThen,
  scriptOnStack,
  slotsOf, exposeInterface
} from './webidl.js';
import { INTERFACES_TAKEN, LEGACY_WINDOW_ALIASES } from './generated/bindings.js';
import './url-parse.js';   // defines realmHooks.parseUrl before location.js's load-time use
import { installEngineAnimations } from './web-animations-engine.js';
import './css-animation-events.js';    // registers the rendering update's animation events
import {
  NODE_ELEMENT, isHtml, LINK_LOAD_END_BLOCK, LINK_LOAD_FIRE, LINK_LOAD_QUEUE, LINK_LOAD_QUEUE_GATED, LINK_LOAD_REBUILD,
  PLUGIN_FAILED, PLUGIN_FALLBACK_CHANGED, PLUGIN_LOADED, PLUGIN_LOADS
} from './constants.js';
import {
  isConnected, isScriptElement, scriptFlag, scriptTypeOf, scriptSourceOf, SCRIPT_FROM_EXTERNAL_FILE, SCRIPT_IMPORT_MAP, PREPARE_ERROR, PREPARE_MODULE,
  PREPARE_CLASSIC, PREPARE_IMPORT_MAP, BY_SCRIPT, BY_PARSER, BY_PARSER_LIST, BY_STREAM, setScriptFlag, SCRIPT_RUN, SCRIPT_ALREADY_STARTED
} from './walk.js';
import { SPIN_NAVIGATION, afterMicrotaskCheckpoint, queueResponseTask, queueTask, virtualNow } from './timers.js';
import {
  connectWalkBegin, connectWalkEnd, discardBrowsingContext, frameRealmOf, handleOf, lookup, setDocToken
} from './handles.js';
import { viewportHeight, viewportWidth } from './media-query.js';
import { isDisplayed, isObscured, rectOf, pointerRectOf, pointerTargetOf, scrollIntoView, driverScrollTo, driverScrollBy, frameContentBox, invalidateLayout, ensureInView, hitTest, ensureLayout, forgetCaretMove, flushCssImages } from './layout.js';
import { beginDrag, dragStep, dragFromOutside, DRAG_BEGIN, FIRE_DRAG, INSERT_DROPPED, DRAG_END } from './drag.js';
import { dispatchEvent, dispatchEventForUserAction, fireEvent } from './dispatch.js';
import { answeredInPlace, clientId as swClientIdOf, enableClientMessageQueue, reportAsClient, serviceWorkerFor } from './sw-client.js';
import { ceEnqueueUpgradesOf, ceState, ceTryConnect, ensureOptionSelInit, hasAnyCEDefinitions, connectSelectedContent, performSelectedContentUpdate, selectReconciled } from './custom-elements.js';
import {
  rebuildCascade,
  styleEngineInnerText,
  styleEngineVisibleText
} from './cascade.js';
import {
  Event,
  MouseEvent,
  PointerEvent,
  pointerEventInit,
  trustedPointerMove,
  POINTER_MOVE,
  POINTER_NO_DRAG,
  POINTER_FORCE_DRAG,
  POINTER_BEGIN_ONLY,
  POINTER_ABANDON,
  POINTER_INTO_FRAME,
  POINTER_LEAVE,
  POINTER_MENU,
  POINTER_STILL,
  POINTER_DRAGGING,
  POINTER_PRESS,
  POINTER_RELEASE,
  WheelEvent,
  eventState,
  firePageTransitionEvent,
  isGlobal,
  listenersOf
} from './events.js';
import { deliverMutations, flushMutationDelivery, hasQueuedRecords, hasObservers, engineWritten, noteParsedChange } from './mutation-observer.js';
import { blobContent, pickedFile }          from './blob.js';
import { filesOf } from './file-list.js';
import { setCrossOriginIsolated, thrownDetail, visualViewport } from './platform-globals.js';
import { captureSecureContextHolders, exposeSecureContextConstructs } from './secure-context.js';
import './streams.js';                 // WHATWG Streams globals + TextDecoder/EncoderStream
import { logError, logThrew, logUncaught }       from './console.js';
import { installDomClassAliases }      from './dom-class-aliases.js';
import './xpath.js';
import { contentTypeEssence } from './mime.js';
import { asciiTokens } from './ascii.js';
import { registerImportMap } from './esm-loader.js';
import {
  Element,
  createWindowDocument,
  parseHtmlIntoLive,
  parseXmlIntoLive,
  writeScriptCreated,
  closeScriptCreated,
  resumeScriptCreated,
  resumeFragment,
  readinessChanged, removedFramesSettled, setAttribute, focusElement, navigateByAttributes, renavigateFrame, reloadFrame, setHoveredElement, setLoadedType,
  textSelectionChanged, commitChangeKeepingFocus, tokensOf
} from './dom-nodes.js';
import { contenteditableHost } from './form-helpers.js';
import { invalidateArena, parentNodeOf } from './native-query-shadow.js';
import {
  FN_BUILD_QUEUED, FN_COMMIT_PENDING, FN_CONTEXT_READY, FN_DEFERRED_SW, FN_HISTORY_REPLACE, FN_PUT_OFF, FN_URL_NAV, FN_LOAD_FIRED, FN_LOAD_IN_PROGRESS, FN_LOAD_OWED, FN_RESOURCE_NAV, supersedeFrameNavigation,
  FN_URL_RELOAD, FN_URL_SRC, FC_LOADED, FC_NAV, FC_PENDING_BLOB, BLOB_RESOLVE, BLOB_SNAPPED,
  frameBlobLoaded, frameContent, frameNavHas, frameNavigationFinalized, isFrameElement, isPluginElement, setFrameContent,
  setFrameNav, setFrameNavUrl
} from './frame-nav.js';
import { parseURL } from './url-parse.js';

// Side-effect modules — globalThis wirings.
import './abort.js';
import './canvas.js';
// Side-effect import: installs `screenshot`, the paint entry `save_screenshot` calls.
import './paint.js';
import { runSourceInsertionStep } from './media.js';
import './dialogs.js';
import { TextEncoder } from './encoding.js';
import './reporting.js';
import './csp.js';
import './event-source.js';
import './websocket.js';
import './fetch.js';
import './cache-storage.js';   // CacheStorage/Cache (globalThis.caches) — depends on fetch.js's Request/Response
import './file-reader.js';
import { selectWordAt, showPicked, notifySelectPicked, spinNumber, slideTo, fireChange, heldModifiers, modifierInit } from './form-fields.js';    // (…and the host's form entry points: `formSerialize`, …)
import './broadcast-channel.js';
import './close-watcher.js';
import './history.js';
import './host-queries.js';
import './idb.js';
import {
  CONNECT_BASE, CONNECT_COLOR_SCHEME, CONNECT_CONTENT_LANGUAGE, CONNECT_CSP, CONNECT_CUSTOM, CONNECT_DEFAULT_STYLE, CONNECT_DIALOG, CONNECT_FRAME, CONNECT_LINK, CONNECT_PLUGIN, CONNECT_META_REFERRER, CONNECT_NONCE,
  CONNECT_OPTION, CONNECT_REFRESH, CONNECT_SCRIPT, CONNECT_SELECT, CONNECT_SELECTEDCONTENT, CONNECT_SOURCE, CONNECT_STYLE, CONNECT_USE,
  LINK_MODULEPRELOAD, LINK_PRELOAD, RELATIVE_ROOT, SHADOW_DECLARATIVE, STATE_INITIAL_ABOUT_BLANK,
  connectionStepElementsIn, connectionStepsOf, linkTypesOf, relativeOf,
  setStateBit, shadowIs, parentOrHostOf, nodeDocumentOf, shadowRootOf, getAttribute, selectConnectedOf, selectNodeParsedOf
} from './native-query-shadow.js';
import './navigator.js';
import './webauthn.js';
import './observers.js';
import './geometry.js';
import { DataTransfer } from './data-transfer.js';
import { installWindowInterface, prepareWindowInterface } from './window.js';
import './worker-globals.js';
import './selection.js';
import { installLazyPropertyAttributes } from './style-proxy.js';
import { constructedSheetOf } from './cssom.js';
import './tz-override.js';
import './unhandled-rejection.js';
import './url.js';
import './origin.js';
import './url-pattern.js';
import './view-transitions.js';
import './headers.js';
import './window-events.js';
import './workers.js';
import './xhr.js';
import { bodyOf, documentElementOf } from './document-tree.js';
import { DOMException } from './dom-exception.js';
import { subresourceHost } from './subresource-host.js';
import { setObtainHost } from './obtain-host.js';
import { realmURL } from './document-origin.js';
import { attrsOf, holdRealmDocument, nidOf, nodeTypeOf, tagOf, isShadowRoot } from './node-identity.js';
import { currentScriptOf, setCurrentScript, setEncoding, setCompatMode } from './document-state.js';
import {
  dom, engineOf, hooksOf, hostNamespace, hostObject, hostSteps, installPlatformToString,
  listAppend, listBuild, listFilter, listFrom, listJoin, listMap, listPush, newList, NO_ARGUMENTS, pageList,
  rawWindowOf, realmGlobalOf, realmHooks, runScript, stepsOf
} from './engine.js';
import {
  arrayBufferIsView, arrayIsArray, InternalMap, InternalSet, mathFloor, mathMax, mathRound, numberIsFinite, objectAssign, objectHasOwn, objectKeys,
  objectToString, reflectApply, stringSlice, typedArrayOf
} from './intrinsics.js';
import { OPTION_RUN, OPTION_PERFORM } from './generated/engine/validity.js';
import { ABORT_REQUESTS, ABORT_NOW, ABORT_BITS } from './generated/engine/unload_walks.js';
import {
  LOAD_NONE as FRAME_LOAD_NONE, LOAD_NOW as FRAME_LOAD_NOW, LOAD_BUILD as FRAME_LOAD_BUILD,
  LOAD_TASK as FRAME_LOAD_TASK, LOAD_PHASE_RUN as FRAME_PHASE_RUN, LOAD_PHASE_BUILD as FRAME_PHASE_BUILD,
  LOAD_PHASE_FIRE as FRAME_PHASE_FIRE, LOAD_PHASE_FIRE_NOW as FRAME_PHASE_FIRE_NOW, LOAD_ASK as FRAME_STEP_ASK,
  LOAD_ABORT as FRAME_STEP_ABORT, LOAD_FINALIZE as FRAME_STEP_FINALIZE, LOAD_QUEUE as FRAME_STEP_QUEUE,
  LOAD_TAKE_GATE as FRAME_STEP_TAKE_GATE, LOAD_BUILD_NOW as FRAME_STEP_BUILD_NOW, LOAD_LATER as FRAME_STEP_LATER,
  LOAD_UNLOAD as FRAME_STEP_UNLOAD, LOAD_MICROTASK as FRAME_STEP_MICROTASK, LOAD_FIRE as FRAME_STEP_FIRE,
  LOAD_PAY as FRAME_STEP_PAY, ATTR_NAV_NO_ENTRY, DUE_PAID as FRAME_LOAD_PAID, DUE_FIRE as FRAME_LOAD_DUE,
  SRC_NAVIGATES, SRC_NOWHERE
} from './generated/engine/frame_navigation.js';
import { GENERATION as DOC_GENERATION } from './generated/engine/document_state.js';
import {
  PHASE_BEGUN as LANDING_BEGUN, PHASE_TASK as LANDING_TASK, PHASE_RELEASED as LANDING_RELEASED,
  PHASE_IN_ORDER as LANDING_IN_ORDER, QUEUE_GATED, QUEUE_LATE, QUEUE_SPECULATIVE, QUEUE_TIMER, RUN_CLASSIC, RUN_LOADED,
  RUN_ERROR, RUN_MODULE, END_ABORTED as THE_END_ABORTED,
  END_READY as THE_END_READY, END_RUN_LISTED as THE_END_RUN_LISTED, END_UNFETCHED as THE_END_UNFETCHED,
  END_DELIVER as THE_END_DELIVER, END_CONTENT_LOADED as THE_END_CONTENT_LOADED, END_SUSPEND as THE_END_SUSPEND,
  PREPARED_ERROR, PREPARED_IMPORT_MAP, PREPARED_MODULE, PREPARED_CLASSIC, WAIT_SPIN, WAIT_SERVER, WAIT_AWAIT, WAIT_GO,
  WAIT_SHEETS, RUN_PARSER_SCRIPT, RUN_PARSER_EVENT, RUN_PARSER_MODULE, STEP_QUEUE as LAND_QUEUE, STEP_RUN as LAND_RUN,
  STEP_FAILED as LAND_FAILED, STEP_EXECUTE as LAND_EXECUTE, STEP_EXECUTE_IN_ORDER as LAND_EXECUTE_IN_ORDER
} from './generated/engine/script_lists.js';
import { DOCUMENT_MEDIA, DOCUMENT_TEXT, DOCUMENT_XML } from './generated/engine/mime.js';
import { FRAME_DEFERRED, FRAME_KEPT, FRAME_LATER, FRAME_ERROR, FRAME_PLUGIN } from './generated/engine/frame_response.js';
import {
  FIRE_POINTER, FIRE_MOUSE, FOCUS as PRESS_FOCUS, CARET as PRESS_CARET, WORD as PRESS_WORD, READ_TEXT,
  COLLAPSE as PRESS_COLLAPSE, COLLAPSE_OUTSIDE as PRESS_COLLAPSE_OUTSIDE,
  COLLAPSE_SELECTED as PRESS_COLLAPSE_SELECTED, SELECTED, EXTEND as PRESS_EXTEND,
  PRESS_EXTEND as PRESS_BEGIN_EXTEND, PICKED, NOTIFY_PICKED, CONTROL_SELECTED, SPIN, COMMIT_SPIN, SLIDE, COMMIT_SLIDE
} from './generated/engine/pointer.js';
import {
  DUE_PARSED, DOC_LOAD_OVER, DOC_LOAD_FIRED, DOC_LOAD_CONTENT_LOADED, DOC_LOAD_FLUSH, DOC_LOAD_LOOK, DOC_LOAD_ASK_PARENT,
  DOC_LOAD_READY, DOC_LOAD_FIRE, DOC_LOAD_SHOW, DOC_LOAD_FINISH, DOC_LOAD_FONTS, DOC_LOAD_ENTRY
} from './generated/engine/document_lifecycle.js';
import { LAY_OUT_SHOWN } from './generated/engine/walk_ops.js';
import { START as RANGE_START, END as RANGE_END } from './generated/engine/ranges.js';
import { selectionStarts } from './selection.js';
import { CLICK_SUBMIT } from './generated/engine/navigation_plan.js';

// (…the `Array.isArray` and `Object.keys` the snapshot had, for the host steps that walk what the host hands them)
const isArray = Array.isArray, objectKeysOf = Object.keys;

// The host steps of the engine's own fetches (subresource-host.js), for the modules that cannot import them: the
// rendering update's CSS images (layout.js), a face's sources (font-metrics.js).
setObtainHost(subresourceHost);

// The Window's other names for interface objects ([LegacyWindowAlias]): DOMMatrix's WebKitCSSMatrix and URL's webkitURL —
// the same objects (a worker's scope drops them, worker-globals.js). (…not DOMPoint's SVGPoint, DOMRect's SVGRect and
// DOMMatrix's SVGMatrix, interfaces of their own: svg-values.js)
// (…an interface no implementation here answers has none: its alias would be undefined)
for (const [name, aliases] of Object.entries(LEGACY_WINDOW_ALIASES)) {
  if (globalThis[name] === undefined) continue;
  for (const alias of aliases) exposeInterface(alias, globalThis[name]);
}

(function () {
  'use strict';

  // The realm's own DOMException where another realm's code throws one into it — not the global's, a page's to assign or
  // redefine.
  realmHooks.domException = DOMException;
  // The style engine answers computed style — and runs the page's animations, whose constructors a page feature-probes
  // before using `animate()` — in every document realm: the runtime installs it there after this bundle has run. A
  // worker has neither (the Web Animations interfaces are `[Exposed=Window]`).
  hostSteps.enableStylo = () => {
    realmHooks.stylo = true;
    installEngineAnimations();
  };

  // Mouse-event types need MouseEvent so click-handler readers see
  // `.button` / `.shiftKey` / `.ctrlKey` / `.altKey` / `.metaKey`
  // alongside the bubbling flags. Falls back to Event for keyboard /
  // generic events.
  const MOUSE_EVENT_TYPES = new InternalSet([
    'click', 'dblclick', 'mousedown', 'mouseup', 'mouseover', 'mouseout',
    'mouseenter', 'mouseleave', 'mousemove', 'contextmenu'
  ]);
  // Trusted dispatch for the testdriver shim: WebDriver input injection is a
  // user-agent action, dispatched as the driver's own user actions are — trusted,
  // a UI event's view the window — with the UA's steps that follow a user's press
  // (a dialog's light dismiss) — but called from the test's script, still on the stack, so with no microtask
  // checkpoint between its listeners (dispatch.js's head).
  hostSteps.dispatchTrusted = dispatchEventForUserAction;

  hostSteps.dispatchEvent = function (h, type, init) {
    const n = lookup(h);
    if (!n) return false;
    const typeStr = String(type);
    const ctor = MOUSE_EVENT_TYPES.has(typeStr) ? MouseEvent : Event;
    // Capybara's `.trigger("click")` is a synthetic-but-real click; in
    // real browsers it bubbles and is cancellable, which is what makes
    // Turbo Drive's window-capture LinkClickObserver intercept the
    // navigation. Empty init turns it into a non-bubbling event that
    // never reaches window-level listeners; default bubbles+cancelable
    // to `true` so the dispatch matches a user click.
    const merged = { __proto__: null, bubbles: true, cancelable: true, ...init };
    return dispatchEvent(n, new ctor(typeStr, merged));
  };

  // `globalThis.HTMLElement` (a real `class extends Element` with a
  // namespace-keyed `instanceof`) is installed by `installDomClassAliases`;
  // user classes do `class MyThing extends HTMLElement`, whose `super()`
  // reaches its constructor, which makes the element by `Element`'s. CE lifecycle (registry,
  // upgradeElement, connect/disconnect hooks, attributeChangedCallback,
  // "ask for a reset" on `<option>` insert into single-select) lives
  // in `custom-elements.js`.
  realmHooks.fireCEConnect = fireCEConnect;
  // Connection steps for ONE element — each element of a connected subtree that has one, as the engine names them
  // (connection_steps.rs `has_connection_step`: a step added here for an element it does not name never runs — add
  // its tag or its condition there too). Selects encountered are pushed to `selects` so the caller can run
  // the selectedness algorithm once every descendant option is initialised.
  // Shared by fireCEConnect (whole-subtree walk) and drainStreamConnect (the
  // streaming parser's incremental connect cursor) so both connect / upgrade /
  // fire-load identically — exactly once per element.
  // HTML's embed setup steps and object processing model — run as the element connects, as its `src` / `data` / `type`
  // change, and as one that waited for it is rendered: its resource fetched by a navigation of it, as a frame's is
  // (plugins.rs), whose response says what it shows — a document, which its content navigable is made for, or none
  // (`pluginShows`).
  function processPluginElement(el, connecting = false) {
    const done = dom.pluginBegin(nidOf(el), nidOf(nodeDocumentOf(el)));
    if (!(done & PLUGIN_LOADS)) return pluginShows(el, done, connecting);
    // (…its session history entry replaced: HTML's `historyHandling` "replace")
    const asked = dom.frameAttributesNavigate(el);
    navigateByAttributes(el, true, asked[0] === ATTR_NAV_NO_ENTRY ? null : asked[1]);
  }
  // …and one that shows no document, its content navigable destroyed where it has one: its `load`, or its `error`, fired
  // — none for one that waits to be rendered (plugins.rs `waits`).
  function pluginShows(el, done, connecting = false) {
    if (frameRealmOf(el) !== null || frameNavHas(el, FN_LOAD_FIRED)) discardBrowsingContext(el);
    if ((done & PLUGIN_FALLBACK_CHANGED) && !connecting) processNestedPlugins(el);
    if (done & (PLUGIN_LOADED | PLUGIN_FAILED)) {
      subresourceLoadTask(el, () => { if (isConnected(el)) fireEvent(el, new Event(done & PLUGIN_FAILED ? 'error' : 'load')); });
    }
  }
  // …an `<object>` showing its fallback content or no longer, its plugins among its descendants processed again, in one
  // tree-order pass whose each reads what those above it set — but as it connects, when the connect walk reaches them
  // after it: they are its fallback content again, or no longer.
  function processNestedPlugins(el) {
    for (let i = 0, list = connectionStepElementsIn(el); i < list.length; i++) {
      const d = list[i];
      if (d !== el && isPluginElement(d)) processPluginElement(d, true);
    }
  }
  // …those that waited to be rendered and are now, at the rendering update.
  realmHooks.resumePlugins = () => {
    const rendered = dom.pluginsRendered();
    for (let i = 0; i < rendered.length; i++) processPluginElement(rendered[i]);
  };
  realmHooks.processPlugin = processPluginElement;
  // An element's connection steps — those the engine says connecting it runs (connection_steps.rs `CONNECT_*`), in
  // the order below.
  // (…what connecting an option asks of its select: `__dom.optionConnecting`, validity.rs `OPTION_*`)
  function connectOneElement(el, selects, parsed = false) {
    const steps = connectionStepsOf(el);
    if (steps === 0) return;
    // HTML option selectedness: initialise from the authored `selected`
    // content attribute exactly once (parse-time default), unless the
    // IDL setter already dirtied it. After this the attribute-change
    // steps + the select algorithm maintain it. See custom-elements.js.
    if (steps & CONNECT_OPTION) {
      ensureOptionSelInit(el);
      // (…and what its insertion, by the parser among options connected before, and its post-connection steps ask of its
      // select: validity.rs `option_connecting`)
      const asked = dom.optionConnecting(nidOf(el), parsed);
      if (asked) {
        const select = asked[0], how = asked[1];
        if (how & OPTION_RUN) selectReconciled(selectConnectedOf(select));
        if (how & OPTION_PERFORM) performSelectedContentUpdate(select);
      }
    }
    if (steps & CONNECT_SELECT) listPush(selects, el);
    // (…what follows for what is connected: the parser goes on in an element a script took out of the document)
    if (parsed && (steps & ~(CONNECT_OPTION | CONNECT_SELECT)) !== 0 && !isConnected(el)) return;
    // An open dialog connected runs its setup steps — on its document's open dialogs list, its close watcher made —
    // which its removing steps undid (dialogs.rs).
    if (steps & CONNECT_DIALOG) dom.dialogSetupSteps(el);
    // A `<selectedcontent>`'s post-connection steps: its select's selection shown in it now, in the connect walk's document
    // order — nothing where the parser's pauses showed it already.
    if (steps & CONNECT_SELECTEDCONTENT) connectSelectedContent(el);
    // An SVG `<use>`'s external document is fetched when it is connected, with its Resource Timing entry, and a plugin
    // element's resource is processed.
    if (steps & CONNECT_USE) dom.fetchTimedResources(nidOf(el), nidOf(nodeDocumentOf(el)), false, subresourceHost);
    if (steps & CONNECT_PLUGIN) processPluginElement(el, true);
    // (…a `<meta http-equiv=refresh>` inserted into this document — its tree, not a shadow tree in it — its content
    // given and not empty: HTML's refresh pragma)
    if ((steps & CONNECT_REFRESH) && relativeOf(el, RELATIVE_ROOT) === globalThis.document) {
      const content = getAttribute(el, 'content');
      if (content) declarativeRefresh(content, true);
    }
    // Dynamically-inserted <script> elements should evaluate when
    // they become part of the document. Rails-UJS's `dataType:
    // 'script'` AJAX path creates a `<script>` with `.text = response`
    // and appends to head; without this hook the response never runs
    // and AJAX flows that depend on it (Redmine's show_api_key.js.erb
    // toggling visibility) silently no-op. Only do this *after* the
    // initial page-load script pass completes — otherwise the
    // initial pass would double-eval scripts that appendChild
    // surfaced via fireCEConnect during the page-build phase. During a
    // streaming parse __inHTMLGrafting is also true, so the parser's own
    // <script>s run at their `</script>` (`__streamHooks.onScript`), not here.
    // (An earlier script in this same insertion batch may have removed a later one before the walk reaches it — a
    // disconnected script, which the preparation leaves alone: later-script-removed-by-earlier-script.)
    if ((steps & CONNECT_SCRIPT) && !__inHTMLGrafting) maybeRunScript(el);
    // Vite's preload-helper appends `<link rel="stylesheet">` for
    // CSS deps in a chunk's dependency list and awaits the link's
    // `load` event before resolving the chunk's dynamic-import
    // chain. Real browsers fire `load` once the stylesheet is
    // fetched and parsed; without this hook the lazy MediaContainer
    // / public.tsx `[data-component]` portal mount stalls forever.
    // `rel="modulepreload"` / `rel="preload"` get the same treatment
    // — the helper waits on them with the same pattern.
    // (…its fetch made under the policy its document has as it is inserted (link_loads.rs) — a parsed one's noted as the
    // parser inserted it: sheet_feed.rs `parsedSheets`)
    if (steps & CONNECT_LINK) {
      if (!__inHTMLGrafting || dom.requestPolicy(nidOf(el)) === undefined) dom.noteRequestPolicy(nidOf(el));
      maybeFireLinkLoad(el);
    }
    // A connected CSS `<style>` fires `load` once its sheet is ready: its `@import` tree in, each level landed as its
    // server took, or the next task's for a block that imports nothing (`maybeFireStyleLoad`).
    if (steps & CONNECT_STYLE) maybeFireStyleLoad(el);
    // A <source> connecting under a media element runs its insertion step (sets
    // the media's networkState). Covers single appendChild / parser / innerHTML
    // inserts; the fragment path already ran it during parenting (idempotent —
    // gated on NETWORK_EMPTY), so this is a no-op there.
    if (steps & CONNECT_SOURCE) runSourceInsertionStep(el, parentOrHostOf(el));
    if (steps & CONNECT_FRAME) {
      // The frame's post-insertion step: its browsing context now exists, so
      // contentWindow becomes non-null. Set in this tree-order connect walk so a
      // script connected later in the same batch observes it (and one connected
      // earlier does not). See the contentWindow getter.
      setFrameNav(el, FN_CONTEXT_READY, true);
      // (…and its attributes processed, which navigate it nowhere where its `src` is a document above it:
      // frame_navigation.rs `processFrameSrc` — no build, no `load`, and none of a `src` given it while in no document — or,
      // the parser's, to where it was as its page, made again by a traversal, was left: `place_parsed_frame` — or later)
      const leads = dom.processFrameSrc(el, true, __inHTMLGrafting);
      if (leads === SRC_NOWHERE) setFrameNavUrl(el, FN_URL_SRC, undefined);
      else if (leads === SRC_NAVIGATES) maybeFireFrameLoad(el, true);
    }
    // `<meta http-equiv=default-style>` selects a stylesheet set (enabling its
    // titled alternate sheets). Its post-insertion step rebuilds the cascade
    // SYNCHRONOUSLY — running here in the tree-order connect walk, a script
    // connected later in the same batch observes the new style, one connected
    // earlier does not (the WPT default-style-meta-from-fragment ordering). An
    // ordinary <style>/<link> insert only marks the cascade stale, which the
    // next read of style hands the engine (sheet_feed.rs `fresh`).
    if (steps & CONNECT_DEFAULT_STYLE) rebuildCascade();
    // `<meta name="referrer">` sets its document's referrer policy as it is connected — in this walk, so a script
    // connected before it in the same batch fetches under the policy it had (the engine's: url_ops.rs
    // `meta_referrer_steps`).
    if (steps & CONNECT_META_REFERRER) dom.metaReferrerSteps(nidOf(el));
    // `<meta name="color-scheme">` says what its page's root is shown in (the engine's: color_scheme.rs).
    if (steps & CONNECT_COLOR_SCHEME) dom.metaColorSchemeSteps(nidOf(el));
    // `<meta http-equiv="content-language">` sets its document's pragma-set default language as it is inserted — every
    // element's language whose ancestors say none (language.rs `content_language_steps`).
    if (steps & CONNECT_CONTENT_LANGUAGE) dom.contentLanguageSteps(nidOf(el));
    // `<meta http-equiv="content-security-policy">` adds its policy to its document's CSP list as it is inserted, a child
    // of its `<head>` — what governs every script, handler and fetch after it (csp.rs `csp_meta_inserted`).
    if (steps & CONNECT_CSP) dom.cspMetaSteps(nidOf(el));
    // A `<base>` freezes its document's base URL, unless that policy blocks the one it names.
    if (steps & CONNECT_BASE) dom.baseSteps(nidOf(el));
    // (…what a script or a clone inserts has had it: `fireCEConnect`)
    if (parsed && (steps & CONNECT_CUSTOM)) ceTryConnect(el);
    // HTML "nonce" hiding: once an element with a nonce content attribute is connected, the attribute is emptied, so it
    // can't be exfiltrated via a CSS attribute selector — a change of the attribute like any other, with its record and
    // its reaction — and the element's nonce kept. An atomic move (moveBefore) skips connection steps, so it preserves
    // the attribute; insertBefore / appendChild (which connect) clear it.
    if (steps & CONNECT_NONCE) {
      const nonce = dom.hiddenNonce(el);
      if (nonce !== undefined) {
        setAttribute(el, 'nonce', '');
        dom.setNonce(el, nonce);
      }
    }
  }
  // The elements of `subtrees`, inserted together, connected: first each custom element its reaction enqueued, then every
  // other step, a script's run among them — DOM's "insert" collects its static node list "before calling the
  // post-connection steps on any one of them" — so one a script of theirs takes out is connected before it is disconnected.
  // (…but those `addedLater` says a later change connects: dom-nodes.js `finishChanges`)
  function fireCEConnect(subtrees, addedLater = null) {
    // Selects whose options were (re)connected in this batch — their
    // selectedness setting algorithm runs once after the walk, when every
    // descendant option's selectedness has been initialised (the walk is
    // pre-order, so a select is visited before its options).
    const connectedSelects = newList();
    // The shadow-including subtrees (not the light trees alone) so a connected host's shadow tree
    // connects too — a shadow-tree <script> prepares/executes and shadow CEs
    // upgrade + fire connectedCallback. `fireCEDisconnect` / `fireCEMoveReactions`
    // use the same shadow-aware order, so the lifecycle stays balanced. Only the elements with a step of their own
    // are visited: the engine names them (`connectionStepElementsIn`), and a plain `<div>` has none.
    const connecting = (subtree) => {
      const els = connectionStepElementsIn(subtree, true);
      return addedLater === null ? els : listFilter(els, (el) => !addedLater(el, subtree));
    };
    let els = connecting(subtrees[0]);
    if (subtrees.length > 1) {
      const all = newList();
      listAppend(all, els);
      for (let i = 1; i < subtrees.length; i++) listAppend(all, connecting(subtrees[i]));
      els = all;
    }
    // Track connect-walk nesting so a frame's contentWindow reports null until
    // its own (tree-order) connect step runs — see the contentWindow getter.
    connectWalkBegin();
    try {
      if (hasAnyCEDefinitions()) {
        for (let i = 0; i < els.length; i++) if (connectionStepsOf(els[i]) & CONNECT_CUSTOM) ceTryConnect(els[i]);
      }
      for (let i = 0; i < els.length; i++) connectOneElement(els[i], connectedSelects);
    } finally {
      connectWalkEnd();
    }
    settleConnectedSelects(connectedSelects);
  }
  // The selects a connect batch (re)connected options of (`connectedSelects`), once every option's selectedness is
  // initialised: settled — the engine's (selected_content.rs `selectConnected`).
  function settleConnectedSelects(connectedSelects) {
    for (let i = 0; i < connectedSelects.length; i++) {
      selectReconciled(selectConnectedOf(connectedSelects[i]));
    }
  }
  // Streaming parser connect cursor: the tree builder collects each appended
  // element into `__streamPendingConnect`; before every parser-blocking script
  // runs (and once at end-of-parse) we connect/upgrade exactly the elements
  // appended since the last drain — O(total nodes) across the parse, never the
  // O(N²) of re-walking the whole document per script. The list is in document
  // (append) order, so connectedCallback fires in tree order.
  let __streamPendingConnect = null;
  // (…whether `el` is one of them: custom-elements.js `upgradeElement`, on a `define` the parse ticked — rare, so a scan)
  realmHooks.awaitsParserConnect = (el) => {
    const pending = __streamPendingConnect;
    if (pending === null) return false;
    for (let i = 0; i < pending.length; i++) if (pending[i] === el) return true;
    return false;
  };
  function drainStreamConnect() {
    const pending = __streamPendingConnect;
    if (!pending || !pending.length) return;
    // Snapshot + clear first: connecting an element can append more (a CE
    // connectedCallback), which must queue onto a fresh cursor, not this batch.
    __streamPendingConnect = newList();
    ceState.parsing++;
    try { connectBatch(pending, true); } finally {
      ceState.parsing--;
      queueReleased(dom.sheetBlockSettle(pending));
    }
  }
  // …a batch a parser built (`shadows` whether with the shadow trees their constructors made them).
  function connectBatch(pending, shadows) {
    const connectedSelects = newList();
    // Same connect-walk-depth tracking as fireCEConnect: a parser-blocking
    // <script> draining here must see a not-yet-connected later frame as null.
    connectWalkBegin();
    // (…the elements' custom element reactions run as the batch ends, as the parser's insertion of each runs its own
    // as it ends: HTML "insert an element at the adjusted insertion location", an element queue pushed around it)
    const ce = ceEnter();
    try {
      for (let i = 0; i < pending.length; i++) {
        const el = pending[i];
        connectOneElement(el, connectedSelects, true);
        // …and its SHADOW tree. The parser queues each node it inserts, so a tree it builds needs
        // no descent here — but a custom element's constructor runs at its START TAG, which is
        // where `attachShadow` usually happens, and the parser queues none of the shadow tree the
        // constructor builds. Left alone, that tree was never connected at all: a nested custom
        // element inside it stayed un-upgraded for the life of the page (`::part` forwarding
        // tests, where an outer element's template holds an inner one), and a shadow `<script>`
        // never ran. `fireCEConnect` has always used the shadow-including walk for exactly this;
        // this is the parser's incremental cursor agreeing with it. (A declarative shadow root's
        // tree is the parser's, queued node by node: walked here too, its custom elements were
        // connected twice.)
        const root = shadows ? shadowRootOf(el) : null;
        if (root && !shadowIs(root, SHADOW_DECLARATIVE)) {
          const els = connectionStepElementsIn(root, true);
          for (let k = 0; k < els.length; k++) connectOneElement(els[k], connectedSelects, true);
        }
      }
    } finally {
      connectWalkEnd();
      ceLeave(ce);
    }
    settleConnectedSelects(connectedSelects);
  }
  // Connect + upgrade everything the parser appended up to here (grafting still on), the cascade made fresh first for the
  // style sheets that came in (sheet_feed.rs `parsedSheets`). With no throw-on-dynamic-markup-insertion
  // counter raised: HTML raises it around creating a parsed element alone ("create an element for a token", the engine's
  // build: html-tree-builder.js `hostSteps.constructParsedElement`), and runs the insertion reactions — a connectedCallback
  // — with none ("insert an element at the adjusted insertion location"), so a `document.open()` there opens.
  function connectParsed(beforeScript) {
    dom.parsedSheets(beforeScript);
    engineWritten();
    drainStreamConnect();
    // (…and a sheet fetched that blocks the script about to run has the parser wait on it, its `async` scripts landing
    // with that: the mark of the tasks its wait runs first noted at script nesting level zero, past the connection steps
    // of what was parsed, for that script to take — script_lists.rs `Landed`, `parserSheetWait`)
    if (beforeScript) dom.parserSheetWait();
  }
  // Streaming-parse hooks handed to `parseHtmlIntoLive`: what the engine's build of each batch of the page (html_parse.rs
  // `htmlRunBuilt`) leaves the page's own steps — the elements it inserted connected and upgraded incrementally, the
  // customizable selects mirrored as their options go in, and each parser-blocking <script> run inline at its
  // `</script>` against the partial, connected tree.
  const __streamHooks = {
    // A custom element the engine constructed went in, its batch built that far (html-tree-builder.js `nextBatch`): it,
    // and what came before it, connected now — its connectedCallback before the next start tag's constructor, as the
    // parser's insertion of it pops the element queue it pushed (Chrome) — and that callback cleaned up after with a
    // microtask checkpoint where one is due (HTML "clean up after running script"), seeing none of what follows it.
    onCustomElementInserted(checkpoint) {
      connectParsed(false);
      if (checkpoint) parserCheckpoint();
    },
    // The microtask checkpoint before a custom element's constructor the engine's build runs at its start tag, and the one
    // its construct callback is cleaned up after with, where they are due (`callbackCleanUpDue`, asked once a parse step:
    // html-tree-builder.js `constructorCheckpoint`), the document's throw-on-dynamic-markup-insertion counter held still —
    // a microtask it queued that opens the document throws (WPT bailout-exception-vs-return-origin).
    callbackCleanUpDue: parserCallbackCleanUpDue,
    checkpoint: parserCheckpoint,
    // An element the engine's build paused at to connect (html_parse.rs `Pause::Connect`), and what came before it,
    // connected now: a content security policy's, which governs what comes after it alone; a frame container, its
    // post-connection steps — a load fired at once where it navigates to about:blank — run before the parser goes on,
    // seeing none of what follows it (Chrome). No constructor runs here, so `document.write` from that load is no
    // markup insertion the counter refuses: it opens the document, as Chrome's does.
    onConnectDue() {
      connectParsed(false);
    },
    // A script the parser put a text into where a `<template for>` patches: prepared now, what came before it connected.
    onScriptPatched(el) {
      connectParsed(false);
      maybeRunScript(el);
    },
    // What a script had taken out of the document as the parser was in it, which the adoption agency put back in: connected
    // as what a script inserts is, its scripts run — and no more as the parser's.
    onSubtreeConnected(el) {
      if (__streamPendingConnect) __streamPendingConnect = listFilter(__streamPendingConnect, (d) => !dom.shadowIncludingInclusiveAncestor(el, d));
      connectParsed(false);
      outsideGraft(fireCEConnect, [el], null);
    },
    // A `document.write` from a script the parser is running parsed what it wrote up to the insertion point
    // (html-tree-builder.js `writeAtScript`): that, and what came before it, connected before `write` returns.
    onWritten() {
      connectParsed(false);
    },
    // A customizable select's node the engine's build paused at (html_parse.rs `select_node`), its childList record
    // queued already — inserted, or (`popped`) its end tag: what it asks of its select is the engine's
    // (selected_content.rs `selectNodeParsed`).
    onSelectNode(node, popped) {
      selectReconciled(selectNodeParsedOf(node, popped));
    },
    // …and what a batch the engine built (by the parse `id`) feeds the stream: its elements with a connection step, queued
    // for the connect cursor; whether a style sheet's element came in, whose sheets and preloads begin now (html_parse.rs
    // `htmlSheetsInserted`); the records it queued notified; and the tree changed for a layout the parse ran already.
    onBuilt(id, connect, sheets) {
      if (connect.length) listAppend(__streamPendingConnect || (__streamPendingConnect = newList()), connect);
      if (sheets) dom.htmlSheetsInserted(id, subresourceHost);
      engineWritten();
      const doc = globalThis.document;
      noteParsedChange(documentElementOf(doc) || doc);
    },
    // The parser at a script's end tag, before the script has an insertion point (HTML: "If the active speculative HTML parser
    // is null and the JavaScript execution context stack is empty, then perform a microtask checkpoint", then prepare it): what
    // was parsed since the last parser-blocking one connected, where this is one, under a fresh cascade where a stylesheet came
    // in — a connectedCallback may make slots, and queue their `slotchange` and mutation records
    // (slotchange-customelements.html) — and the checkpoint, where no script wrote this one: the records delivered to observers
    // whose `document.write` opens the document, and ends this parse, as any task's does.
    onScriptEnd(scriptEl) {
      if (isParserBlockingScript(scriptEl)) connectParsed(true);
      if (parserCallbackCleanUpDue()) parserCheckpoint();
    },
    onScript(scriptEl) {
      // An import map is prepared — registered — the instant its `<script type=importmap>` closes, so a later module
      // script, and a declarative `shadowrootadoptedstylesheets` specifier (resolved when its `<template>` converts at
      // `</template>`), sees the mappings.
      if (scriptTypeOf(scriptEl) === SCRIPT_IMPORT_MAP) {
        maybeRunScript(scriptEl, BY_PARSER);
        return;
      }
      // Only a classic, non-deferred, parser-blocking <script> runs inline mid-parse. A module, and an external `defer` /
      // `async` one, goes on the list of scripts to execute after parsing — where it is connected now (script.rs
      // `list_parser_script`) — which the post-parse `theEnd` pass runs (real-browser ordering); one of a type
      // that runs nothing is left for a later change to prepare.
      // (…its fetch begun there, its landing a task of its own — or its `error` queued, an element task, where its `src` is
      // empty: script_lists.rs `parserScriptBegin`)
      if (!isParserBlockingScript(scriptEl)) {
        beginParserScript(scriptEl, false);
        return;
      }
      // Prepared, its fetch begun: what the parser runs where it stands, or waits on as its pending parsing-blocking
      // script, the script nesting level back at zero as it does (html-tree-builder.js `scriptClosed`, `runPrepared`).
      // (…one a style sheet blocks waits on it too, one wait of the parser's: the tasks queued before either runs first)
      return outsideGraft(prepareParserScript, scriptEl, BY_PARSER, false);
    },
    waitScript: (prepared) => outsideGraft(waitOnFetch, prepared),
    runScript: (prepared) => {
      try {
        return outsideGraft(runPrepared, prepared);
      } finally {
        runSheetWaitersParsed();
      }
    },
    // (…and let go of, whatever came of its wait and its run: `releasePrepared`)
    releaseScript: (prepared) => releasePrepared(prepared),
    // A script-created parser paused beneath a script for its pending parsing-blocking script `prepared`
    // (html-tree-builder.js `runPending`): the task it goes on from, on the networking task source, due as that script is
    // ready as far as can be told now — its fetch landed, the style sheets that block it in (script_lists.rs
    // `scriptPreparedDue`); what is left of its wait that task spins for.
    // (…`again` for one a task found not ready yet — a sheet's `@import`s learnt since it was queued: a moment on at
    // the least, the clock moving with it)
    onPaused(p, prepared, again) {
      resumeAsDue(() => realmHooks.documentParser.resume(p.doc, p.id, prepared), prepared, again);
    }
  };
  function resumeAsDue(resume, prepared, again) {
    const due = dom.scriptPreparedDue(prepared);
    queueResponseTask(resume, again && due < 1 ? 1 : due);
  }
  // The fetch of the parser's `async`, deferred or module script `el` begun, and its landing (`__dom.parserScriptBegin`),
  // `streamed` a streamed fragment's.
  function beginParserScript(el, streamed) {
    const landing = dom.parserScriptBegin(nidOf(el), subresourceHost, streamed);
    if (landing < 0) queueScriptError(el);
    else beginLanding(el, landing);
  }
  // …and the hooks of a streamed fragment's parse (html-tree-builder.js `streamFragment`): what it puts in a document
  // connects at once, as what a script inserts does, and its scripts — those its method was told to run — are prepared at
  // their end tags, no style sheet blocking them: none is in their parser's document.
  realmHooks.fragmentHooks = {
    onBuilt(target, connects) {
      engineWritten();
      noteParsedChange(target);
      if (connects.length === 0) return;
      connectBatch(listFilter(connects, isConnected), false);
      // (…a custom element in no document, or in template contents, upgraded all the same, where its registry defines it, from
      // the backup element queue: HTML "create an element for the token")
      ceEnqueueUpgradesOf(listFilter(connects, (el) => !isConnected(el)));
    },
    // (…connected already)
    onConnectDue() {},
    onScriptPatched(el) { maybeRunScript(el); },
    onSubtreeConnected(el) { fireCEConnect([el]); },
    onSelectNode: __streamHooks.onSelectNode,
    onScriptEnd() {
      if (parserCallbackCleanUpDue()) parserCheckpoint();
    },
    onScript(el, p) {
      if (scriptTypeOf(el) === SCRIPT_IMPORT_MAP) {
        maybeRunScript(el, BY_STREAM);
        return;
      }
      if (isParserBlockingScript(el)) return prepareParserScript(el, BY_STREAM, false);
      beginParserScript(el, true);
      if (attrsOf(el).async == null) listPush(p.fragment.deferred, el);
    },
    waitScript: waitOnFetch,
    runScript: runPrepared,
    releaseScript: releasePrepared,
    onPaused(p, prepared, again) {
      resumeAsDue(() => resumeFragment(p, prepared), prepared, again);
    },
    // HTML "execute the deferred scripts", from a task once the parser has stopped…
    runDeferred(scripts) {
      queueResponseTask(() => {
        for (let i = 0; i < scripts.length; i++) runListedScript(scripts[i], true);
      }, 0);
    },
    // …or none of them, where it was aborted.
    dropDeferred(scripts) {
      for (let i = 0; i < scripts.length; i++) dom.streamedScriptDropped(nidOf(scripts[i]));
    }
  };
  // What a parser-run script — its fetch, the tasks the parser waits on it behind, its body — does runs as an ordinary
  // task's: __inHTMLGrafting OFF, so a <script> it dynamically appends (e.g. div.appendChild(fragment with a <script>))
  // executes synchronously on connection, the way it would in a real browser — the parser's OWN <script>s stay gated by
  // `SCRIPT_ALREADY_STARTED`, so they can't double-run via the connect path while grafting is off.
  function outsideGraft(fn, a, b, c) {
    const prevGrafting = __inHTMLGrafting;
    __inHTMLGrafting = false;
    try { return fn(a, b, c); } finally { __inHTMLGrafting = prevGrafting; }
  }
  // The realm document's script-created parser (`document.open()`, dom-nodes.js; the engine's, document_lifecycle.rs
  // `docOpen`): a live parse as a page load's — its scripts run at their end tags under the streaming hooks, what each
  // write inserts connected as it returns — ended by `close()`, which runs "the end" for it: its deferred scripts, its
  // readiness made interactive (DOMContentLoaded), and a task queued for its readiness complete and its load. Begun, it
  // has none of what the page's parse had queued for its connection. Paused for a pending parsing-blocking script — a
  // `write` beneath a script reached one that is not ready — it goes on from a task (`resume`, `__streamHooks.onPaused`).
  realmHooks.documentParser = {
    open() {
      __streamPendingConnect = newList();
      dom.parserBegins();
    },
    write(doc, id, html) { feedDocumentParser(doc, () => writeScriptCreated(doc, id, html, __streamHooks)); },
    close(doc, id) { feedDocumentParser(doc, () => closeScriptCreated(doc, id, __streamHooks)); },
    resume(doc, id, prepared) { feedDocumentParser(doc, () => resumeScriptCreated(doc, id, prepared, __streamHooks)); },
    loadReleased: () => askParentAboutLoad()
  };
  // …each step, and "the end" once the parse ended — in this step, or in the write a script that closed it ran in. (…none
  // of a step that had nothing to go on with — `resume`'s, `undefined`)
  function feedDocumentParser(doc, run) {
    const prev = __inHTMLGrafting;
    __inHTMLGrafting = true;
    let ended;
    try { ended = run(); } finally { __inHTMLGrafting = prev; }
    if (ended === undefined) return;
    connectParsed(false);
    if (ended) theEndOfScriptCreated(doc);
    // (…a step that left the parser paused for nothing, the document not closed: what was written delays its load no
    // more, nor its container's document's — document_lifecycle.rs `docReleaseWrittenLoad`)
    else if (dom.docReleaseWrittenLoad(nidOf(doc))) askParentAboutLoad();
  }
  // HTML "the end" for a script-created parser's document (`theEnd`): its load the window's, and the frame element's in
  // its parent ("completely finish loading"; Chrome: a written `<body onload>` and then `iframe.onload`, after `close()`
  // returned) — none where the document was opened again before it (document_lifecycle.rs `docLoadDue`).
  function theEndOfScriptCreated(doc) {
    rebuildCascade();
    theEnd(doc, scriptOnStack());
  }
  // (…a classic script, inline or neither `defer` nor `async`: the engine's, script.rs `blocks_parser`)
  function isParserBlockingScript(s) {
    return dom.scriptBlocksParser(nidOf(s));
  }

  // Reassigning a connected stylesheet link's `.href` must re-fetch
  // and re-resolve dependent computed styles, same as the initial
  // connect path — real browsers swap the sheet in place.
  // (…each such fetch made under the policy its document has as it begins: link_loads.rs)
  const refetchLink = (el) => {
    dom.noteRequestPolicy(nidOf(el));
    maybeFireLinkLoad(el);
  };
  realmHooks.linkResourceChanged = refetchLink;
  // …and a `media` or a `type` change or removal: a preload not obtained because that did not match obtains it now, where it
  // does (HTML `rel=preload`: "previously not obtained due to the media attribute"); one obtained is left as it is, and a
  // link of another type too (link_resource.rs `link_plan`).
  realmHooks.linkMatchChanged = (el) => {
    if (dom.linkSkipped(nidOf(el))) refetchLink(el);
  };
  // …and an `as` change of a preload's or a modulepreload's, which obtains it again by the destination it names now
  // (HTML "link type processing": "when the as attribute … is changed"); a stylesheet's `as` is none of its business.
  realmHooks.linkAsChanged = (el) => {
    if (linkTypesOf(attrsOf(el).rel) & (LINK_PRELOAD | LINK_MODULEPRELOAD)) refetchLink(el);
  };

  // A connected `<iframe>` / `<frame>` navigated again — its src / srcdoc set, its own `location`'s navigation taken
  // (dom-nodes.js `renavigateFrame`): the build of its next document queued as a task, whose `load` reaches the handlers
  // an onload-then-navigate chain (`iframe.onload = …; iframe.src = next`) installed.
  realmHooks.onFrameSrcAssigned = maybeFireFrameLoad;
  // …and one its insertion navigates, put off by its lazy loading till now.
  realmHooks.onFrameInserted = (el) => maybeFireFrameLoad(el, true);

  // The iframe/frame element in THIS realm's document whose navigable the given
  // child realm's document is the active document of (navigables.rs) — a deeper
  // frame's is in its own parent realm's, which the host calls this in.
  function findFrameByRealmId(realmId) {
    return dom.frameContainer(realmId);
  }
  // The blob a navigation of a frame to a `blob:` URL loads — a `location` one's taken as it began (location.js
  // `carryPartitionedBlob`), carried by the owning iframe's navigation (frame-nav.js `FC_PENDING_BLOB`) — and, for a frame the
  // host navigates itself (a traversal's: browser.rb `traverse_frame_to_entry`), the blob its navigation
  // to `url` loads, `{bytes, type}`, kept as the document it loaded (`FC_LOADED`) — which a reload of a revoked URL
  // loads again — or none, keeping none: the snapshot its navigation took (`FC_PENDING_BLOB`); a `reload`'s, the bytes
  // the document it reloads was loaded of, its fragment aside; else the blob the URL names now in this window's registry,
  // as the container's own path resolves it — by the frame's storage key where `judged`, not for a traversal's: the
  // blob its entry's URL named as that was first navigated to, whatever document the frame is at now (HTML's URL
  // record keeps its blob URL entry).
  hostSteps.takeFrameNavBlob = function (realmId, url, reload, judged = true) {
    const el = findFrameByRealmId(realmId);
    if (!el) return null;
    if (frameBlobLoaded(el, url, reload, true) === BLOB_RESOLVE) {
      // (…by the frame's own storage key: its document navigates itself — a URL another origin made it resolves none)
      const frame = hostNamespace.contextGlobal(realmId);
      setFrameContent(el, FC_LOADED, !judged || !frame || engineOf(frame).blobUrlUsable(url) ? blobContent(url) : null);
    }
    const content = frameContent(el, FC_LOADED);
    return content && { bytes: content.bytes, type: content.contentType };
  };
  // …and none for a document it loads of anything else: a reload of it loads its URL again.
  hostSteps.forgetFrameLoaded = function (realmId) {
    const el = findFrameByRealmId(realmId);
    if (el) setFrameContent(el, FC_LOADED, null);
  };
  // The frame's document navigated to `url` from within (its `location`, a link targeting it): the container
  // re-navigates to it — its `src` attribute untouched, which a navigation of the nested document never writes (Chrome
  // keeps the attribute as it was) — making the session-history entry `handling` says as it commits, as a `src` change
  // does: 'push' one after the active one, 'replace' one in its place, null none (a traversal's, a reload's).
  // (…`prompted`: its document asked whether it may be unloaded already — a traversal's, before its step)
  // (…`srcdoc` the markup of a traversal's about:srcdoc entry)
  hostSteps.navigateFrameByRealm = function (realmId, url, begun, prompted = false, srcdoc = null, handling = null) {
    const el = findFrameByRealmId(realmId);
    if (!el) return false;
    if (srcdoc !== null) dom.frameTraversalSrcdoc(nidOf(el), srcdoc);
    // A blob: nav snapshotted its bytes at location-set time (before the page
    // revoked the URL) — reuse them so the deferred rebuild survives the revoke.
    try {
      const abs = handling === null ? null : parseURL(url, realmURL() || null);
      const historyUrl = abs === null ? null : abs.href;
      setFrameNav(el, FN_HISTORY_REPLACE, handling === 'replace');
      // (…to its URL, not its `srcdoc`: a navigation of the navigable, not its attributes' processing — a traversal's
      // about:srcdoc entry its markup, `srcdoc`)
      setFrameNav(el, FN_URL_NAV, srcdoc === null);
      // (…a pending scripted-nav response superseded, and the retained bytes those of the snapshot or none)
      const snapped = frameBlobLoaded(el, url, false, false) === BLOB_SNAPPED;
      renavigateFrame(el, snapped ? FC_PENDING_BLOB : null, false, historyUrl, url, begun ?? undefined, prompted);
    } catch (_) {}
    setFrameContent(el, FC_PENDING_BLOB, null);
    return true;
  };

  // The handle of the iframe/frame element that owns child realm `realmId`, when
  // it is in THIS realm's document (call it in the realm that owns the iframe —
  // the main realm for a top-level frame, the parent frame's realm for a nested
  // one). 0 when not found. Lets the host rebuild a contentWindow-reached frame
  // (no `within_frame` entry) by recovering its container element.
  hostSteps.getFrameHandle = function (realmId) {
    const el = findFrameByRealmId(realmId);
    return handleOf(el);
  };

  // A frame element's `load` fired with its "iframe load in progress" flag set (HTML "iframe load event steps"): a
  // `document.open()` of its document from a listener mutes the load the written document would fire at it, which
  // would otherwise run the listener again (document_lifecycle.rs `docOpen`, which reads the flag) — or from a microtask
  // its listeners queued, which the checkpoint after each runs: where the event is itself fired in a checkpoint
  // (`inCheckpoint`), whose nested one runs none, the flag stays set until that one is over.
  let firingFrameLoads = 0;
  function firingFrameLoad(el, ev, inCheckpoint) {
    setFrameNav(el, FN_LOAD_IN_PROGRESS, true);
    firingFrameLoads++;
    try { fireEvent(el, ev); } finally {
      firingFrameLoads--;
      if (inCheckpoint) afterMicrotaskCheckpoint(() => setFrameNav(el, FN_LOAD_IN_PROGRESS, false));
      else setFrameNav(el, FN_LOAD_IN_PROGRESS, false);
    }
  }
  // HTML "stop loading" the navigable of container `el`: the navigation under way cancelled, the `load` it owed with it —
  // its build, still queued, keeping the document it is at: the engine's (frame_navigation.rs `stopFrameLoading`) — and its
  // document's load, which it delayed, asked about again. Whether there was one.
  realmHooks.stopFrameLoading = (el, byStop = false) => {
    const stopped = dom.stopFrameLoading(nidOf(el), byStop);
    if (stopped) frameNavigationFinalized(el);
    return stopped;
  };
  // …this realm's navigable's: the frame's by its parent, the page's or a window's its own plan — and what of that a
  // document opened asks stopped only where its ongoing navigation is a navigation ID, its document aborted then
  // (`opening`); `stop()` whatever it finds, its frames' navigations with it, its document aborted in any case. Whether
  // there was a navigation to stop.
  // (…its `navigation` told, whatever is under way, by `stop()`; a document opened telling it of a navigation it stopped)
  // (…none of a document being unloaded, or asked whether it may be: the navigation goes on, Chrome 159 and Firefox 162)
  realmHooks.stopLoading = (opening = false) => {
    if (!opening && dom.unloading(realmHooks.realmId())) return false;
    if (!opening) {
      // (…a hyperlink's its document is asked of all the same: Chrome 159 and Firefox 162)
      dom.askOfPlanned(realmHooks.realmId());
      realmHooks.abortNavigation();
    }
    const container = realmHooks.frameContainer;
    const parent = container && realmHooks.parent && rawWindowOf(realmHooks.parent);
    const stop = parent && hooksOf(parent)?.stopFrameLoading;
    const stopped = stop ? stop(container, !opening) : dom.stopOwnLoading(!opening);
    if (!opening) for (let i = 0, list = dom.stopChildFramesLoading(); i < list.length; i++) {
      const nid = list[i];
      frameNavigationFinalized(dom.nodeOf(nid));
    }
    if (opening) {
      // (…its document aborted too where it refreshes with no delay: declarative_refresh.rs `refreshes_at_once`)
      if (stopped) realmHooks.abortNavigation();
      if (stopped || dom.refreshesAtOnce()) abortDocumentAndDescendants();
    } else settleStoppedLoads(abortDocumentAndDescendants(false, true));
    return stopped;
  };
  // …and the loads what a `stop()` aborted delayed fired before it returns — a frame's of a document whose own went on, then
  // its container's, up to the top-level document's — each where nothing else delays it. HTML queues a task for them ("the
  // end"); Chrome 159 and Firefox 162 both fire them in it, the parent's document `complete` as a frame's `stop()` returns.
  function settleStoppedLoads(aborted) {
    // (…this document's own the last of them, and each frame's before its frames': `abortDocumentAndDescendants`)
    const own = aborted.length - 1;
    for (let i = own - 1; i >= 0; i--) aborted[i].settleLoadNow();
    if (own >= 0) aborted[own].settleLoadNow();
    let ancestor = parentWindow();
    while (ancestor) {
      const hooks = hooksOf(ancestor);
      if (!hooks) return;
      hooks.settleLoadNow();
      ancestor = hooks.parentWindow();
    }
  }
  realmHooks.settleLoadNow = () => {
    if (dom.loadDelaySettled()) fireLoadTask();
  };
  // HTML "abort a document": its fetches cancelled — an event source's, an image's, a script's, an XHR's and a `fetch()`'s
  // — and its parser's input thrown away (`abortParser`), its `load` none from there; "…and its descendants": which
  // document's requests are cancelled when, and whose rest is aborted at once or on a task of its own, the engine's walk
  // (unload_walks.rs `abortNext`) — each step this realm's, or a frame's through its own hooks.
  function abortRequests() {
    realmHooks.abortWorkerRequests();
    realmHooks.abortXhrRequests();
    realmHooks.abortFetchRequests();
    wakeLandings();
    wakeLinkLoads(dom.sheetLoadsAbort(subresourceHost));
    wakeFontLands();
    wakeLinkLoads(dom.modulePreloadsAbort());
    // (…its FontFaceSet pending on the environment no more: a document whose loading was aborted loads no more — Chrome and
    // Firefox fulfil `ready` and fire `loadingdone` / `loadingerror` once its cancelled faces fail, csim-bench font7 `st1`)
    realmHooks.fontsEnvironmentSettled(globalThis.document);
  }
  realmHooks.abortDocumentRequests = abortRequests;
  // (…`replaced` by a navigation of its navigable under way, which owes its container's load now: Chrome, and HTML's
  // "navigate" setting the navigable delaying its parent's load — none paid for the document it aborts; carried down: a
  // frame of a document a navigation replaces pays its container nothing either — that container's document unloads, its
  // own load never to come: rv-sf-probe `u_nested`, Chrome no `gl`)
  // Answers the hooks of the realms whose documents it aborted there and then, each before its frames' and this one's last
  // — every one of them, `atOnce`.
  function abortDocumentAndDescendants(replaced = false, atOnce = false) {
    const walk = dom.abortWalk(atOnce), aborted = newList();
    try {
      for (let step; (step = dom.abortNext(walk)) >= 0;) {
        const hooks = hooksOf(realmGlobalOf(step >> ABORT_BITS));
        const what = step & ((1 << ABORT_BITS) - 1);
        if (!hooks) continue;
        if (what === ABORT_REQUESTS) hooks.abortDocumentRequests();
        else if (what === ABORT_NOW) {
          hooks.abortOwnDocument(replaced);
          aborted[aborted.length] = hooks;
        } else hooks.setTimeout(() => hooks.abortOwnDocument(replaced), 0);
      }
    } finally {
      dom.walkEnd(walk);
    }
    return aborted;
  }
  realmHooks.abortDocumentTree = abortDocumentAndDescendants;
  // The rest of this realm's own document's abort: its event sources closed, its images' fetches stopped — each on a
  // task, complete and broken (`imageFetchesStop`) — a script's, fetched already, left to the task that would run it
  // (document_lifecycle.rs `aborts`), and its parser aborted. A document whose abort comes to its parser's its load
  // never fires, which delays its parent's no more, and the load its container owes for it is owed no more
  // (`realmHooks.frameLoadPaid`): the parent's goes on, asked about again. One whose abort leaves its load to fire
  // (`docAbortParser`) fires it once what delays it is gone.
  realmHooks.abortOwnDocument = (replaced) => {
    realmHooks.abortEventSources();
    const images = dom.imageFetchesStop();
    const doc = globalThis.document;
    const aborted = dom.docAbortParser(nidOf(doc), images > 0, replaced);
    finishAbortedParser(doc);
    if (aborted) {
      dom.docLoadAborted();
      const parent = parentWindow();
      if (!replaced && parent && realmHooks.frameContainer) hooksOf(parent)?.frameLoadPaid?.(realmHooks.frameContainer);
    } else realmHooks.loadBlockerSettled();
  };
  // …this document, aborted by a navigation of its navigable a script of it began (location_navigation.rs `finish_aborted`):
  // nothing of its own delays its parent's load from there, which its container's, owed the navigation's document, holds.
  hostSteps.documentAborted = () => {
    dom.docLoadAborted();
    finishAbortedParser(globalThis.document);
  };
  // HTML "abort a parser": its readiness `interactive`, then `complete`.
  function finishAbortedParser(doc) {
    while (dom.docAbortStep(nidOf(doc))) readinessChanged(doc);
  }

  // A `load` event of this realm's own fired at `el` — a frame's container its document's load reaches.
  // …and the load a frame's document fired late — its images fetched — reaching its container: the container's own,
  // which its parent's `maybeFireFrameLoad` left to it (frame_navigation.rs `owe_container_load_of`).
  realmHooks.fireDelayedFrameLoad = (el) => {
    dom.frameLoadFired(nidOf(el), virtualNow(), false);
    containerLoad(el, new Event('load'));
  };
  // The container's `load`, for the document its frame has loaded: what it owed — but where another navigation of it is
  // under way, a handler of that document's `load` having begun one, whose own load it owes since.
  function containerLoad(el, ev, inCheckpoint = false) {
    if (frameNavigates(el)) firingFrameLoad(el, ev, inCheckpoint);
    else frameLoadPaid(el, ev, inCheckpoint);
  }
  const frameNavigates = (el) => frameNavHas(el, FN_BUILD_QUEUED | FN_COMMIT_PENDING);
  // …a container's load owed no more — fired (`ev`), or none to fire — and its document's own load, which it delayed,
  // asked about again. (…owed no more BEFORE it fires: a listener navigating the frame again owes the new navigation's)
  function frameLoadPaid(el, ev, inCheckpoint = false) {
    setFrameNav(el, FN_LOAD_OWED, false);
    if (ev) firingFrameLoad(el, ev, inCheckpoint);
    const realm = frameRealmOf(el);
    if (realm != null) stepsOf(realmGlobalOf(realm))?.showLoaded();
    realmHooks.loadBlockerSettled();
  }
  realmHooks.frameLoadPaid = frameLoadPaid;
  // A frame's document's `pageshow`, and what of its load follows it, once its container's `load`, owed still, has fired — Chrome
  // 159 and Firefox 162, HTML the other way round — or, where none is to, by a task: from which phase on (`loadSteps`), 0 none.
  let shownFrom = 0;
  // (…the load of this document, not one another navigation of the container begun since owes; and none of an initial
  // about:blank's, fired there and then, before anything could listen)
  realmHooks.frameLoadOwed = (el) => frameNavHas(el, FN_LOAD_OWED) && !frameNavigates(el);
  function showsAfterContainer(phase) {
    if (dom.documentInitial()) return false;
    const parent = parentWindow(), container = realmHooks.frameContainer;
    if (!parent || !container || !hooksOf(parent)?.frameLoadOwed?.(container)) return false;
    shownFrom = phase;
    realmHooks.setTimeout(hostSteps.showLoaded, 0);
    return true;
  }
  hostSteps.showLoaded = () => {
    if (shownFrom === 0) return;
    const phase = shownFrom;
    shownFrom = 0;
    firePageTransitionEvent('pageshow', globalThis);
    loadSteps(phase);
  };
  // A document's load its images or its frames delay (`fireWindowLoad`): the engine's (frame_navigation.rs
  // `RealmState::load_delay`) — delayed, and the container's load owed to the parent as well once the parent asked for it
  // (`owe_container_load_of`) — fired as a task once nothing delays it (`loadDelaySettled`: its images, its containers' loads
  // owed, its frames' documents whose own is delayed).
  // Something that delayed this document's load is done — an image of its in, a frame's load fired: where nothing does
  // any more, its delayed load fires as a task (`fireLoadTask`) — in the place a frame's load kept for it as it began
  // to fire, where it is that load letting it go (`realmHooks.queueLoadTask`) — and the parent, whose own load this one
  // delayed, is asked again in turn.
  realmHooks.loadBlockerSettled = () => {
    if (dom.loadDelaySettled()) realmHooks.queueLoadTask(fireSettledLoad);
  };
  function fireSettledLoad() {
    const settled = dom.loadDelaySettled();
    if (settled) fireLoadTask();
    return settled;
  }
  // …the last of it a frame a script removed: fired there and then, before the call that removed it returns, and its
  // parent's with it where this one was the last to delay that — Chrome 159 and Firefox 162 both, a task in HTML. (…one
  // removed before the load's own task ran leaves it to that, one a frame's `load` listener removed waits for that event to
  // be over, `frameLoadPaid`, and one an image just made is to delay the load after leaves it to the task its removal
  // queued: `frame.replaceWith(img)`) So too one let go by a frame's document that submitted a form in itself, which delays it no
  // more (`letContainerLoad`).
  realmHooks.framesLetGo = () => {
    if (firingFrameLoads !== 0 || dom.imagesAwaitStable() || !fireSettledLoad()) return;
    const parent = parentWindow();
    if (parent) hooksOf(parent)?.framesLetGo?.();
  };
  // …the task of a form this document, a frame's, submitted in itself past its parse: HTML's navigation, which begins there, aborts
  // it, and Chrome 159 and Firefox 162 fire its container's document's load there and then, whatever a later task navigates. The
  // host takes the submission at the navigation turn, behind what is due (`queueNavigationTurn`).
  realmHooks.letContainerLoad = () => {
    if (!dom.letContainerLoad()) return;
    const parent = parentWindow();
    if (parent) hooksOf(parent)?.framesLetGo?.();
  };
  // (…the engine's too: a media element delaying the load no more, media.rs `load_settled`)
  hostSteps.loadBlockerSettled = () => realmHooks.loadBlockerSettled();
  // …the page, and the frames planned before it, asked whether they may be unloaded (location_navigation.rs
  // `ask_of_page_plan`).
  hostSteps.askOfPagePlan = () => dom.askOfPagePlan();
  // …the navigations planned taken, or come to nothing: the loads that waited for them due again.
  hostSteps.navigationsTaken = () => {
    const left = dom.loadsLeftByNavigations();
    if (left === undefined) return;
    for (let i = 0; i < left.length; i++) hooksOf(realmGlobalOf(left[i]))?.loadDueAgain();
  };
  realmHooks.loadDueAgain = () => realmHooks.queueLoadTask(() => fireLoadTask());

  // The task that fires this document's load — "the end"'s (`realmHooks.taskOfTheEnd`), or one a settled delay queued —
  // and then the container's load it owes its parent, as the engine says (frame_navigation.rs `loadTaskOwes`,
  // `loadTaskPays`): a written document's (`due` "the end"'s answer, document_lifecycle.rs `docLoadDue`: its container's
  // own but where muted) or one the parent left to it.
  function fireLoadTask(due = DUE_PARSED) {
    const owes = dom.loadTaskOwes(due);
    if (!dom.loadTaskPays(owes, hostSteps.fireWindowLoad(), due)) return;
    const container = realmHooks.frameContainer;
    const parent = parentWindow();
    if (parent && container && isConnected(container)) hooksOf(parent)?.fireDelayedFrameLoad?.(container);
  }
  // …this document's parent's, whose own load a frame of it may delay — asked again whenever that may have changed: the
  // frame's load fired (`fireWindowLoad`), or its realm gone (dom-nodes.js `disposeRealm`).
  const parentWindow = () => realmHooks.parent && realmHooks.parent !== globalThis
    ? rawWindowOf(realmHooks.parent) : null;
  realmHooks.parentWindow = parentWindow;
  function askParentAboutLoad() {
    const parent = parentWindow();
    if (parent) hooksOf(parent)?.loadBlockerSettled?.();
  }
  // Fire an iframe/frame ELEMENT's `load` event after the host rebuilt its realm
  // from a POST response (the realm rebuild already fired the child document's own
  // window `load`; this is the OUTER element load the parent observes —
  // `iframe.onload`). Mirrors `maybeFireFrameLoad`'s, minus the realm-build path (the
  // realm already exists); the POST response is the navigation completing
  // (frame_navigation.rs `frameLoadFired`). Called in the realm that owns the element
  // (same routing as `rebindFrameRealm`).
  hostSteps.fireFrameElementLoad = function (h) {
    const el = lookup(h);
    if (!el || !isConnected(el)) return false;
    const due = dom.frameLoadFired(nidOf(el), virtualNow(), true);
    if (due !== FRAME_LOAD_DUE) {
      if (due === FRAME_LOAD_PAID) frameLoadPaid(el);
      return false;
    }
    const ev = new Event('load');
    frameLoadPaid(el, ev);
    // Leave window.event set for the rest of this microtask checkpoint, like the
    // src-path element load (see maybeFireFrameLoad).
    realmHooks.currentEvent = ev;
    return true;
  };

  // `frame.contentWindow.location.reload()` — reload a child realm's CURRENT
  // document (same URL, which the src-reassignment path would skip as unchanged).
  // the engine plans it for the host (frame_navigation.rs `plan_reload`), which takes it at the event loop's
  // navigation turn (so the child realm isn't disposed while its own reload() is on the stack) and then
  // calls this in the realm that OWNS the iframe. `reloadFrame` reuses retained
  // blob bytes so reload survives a revoke.
  hostSteps.reloadFrameByRealm = function (realmId, url) {
    const el = findFrameByRealmId(realmId);
    if (!el) return false;
    // A reload re-navigates to the URL its document was at as `reload()` was called (`url`, its plan's) — a fragment set by
    // script, a `location.href` navigation (to data: or about:blank too, which writes no `src`) — not the
    // `src` attribute (a page that sets `location.hash` and reloads in its load handler would
    // otherwise reload its src forever), nor where a `document.open()` since moved it; a document's at a URL that matches
    // about:srcdoc is its markup again (frame_navigation.rs `frame_source`).
    setFrameNavUrl(el, FN_URL_RELOAD, url || undefined);
    try { reloadFrame(el); } catch (_) {}
    return true;
  };

  // A frame's document replaced by a javascript: URL's string result (javascript_urls.rs `javascriptFrameDocument`), its realm
  // `realmId`, as a task of this realm, so the evaluation that asked is off the frame realm's stack before it goes.
  realmHooks.javascriptDocumentByRealm = function (realmId, navigation, markup) {
    realmHooks.setTimeout(() => {
      const el = dom.javascriptFrameDocument(realmId, navigation, markup);
      const g = realmGlobalOf(realmId);
      if (el === null) {
        hooksOf(g)?.javascriptURLDone();
        return;
      }
      dom.javascriptURLDone(realmId);
      // (…the document it replaces aborted with its descendants where it has yet to load — as the result's document is
      // made active, the old one destroyed ("destroy a document" → "abort a document"): a script its parse waits on runs
      // no more, Chrome and Firefox, rv-sf-probe `u_js_str`; its container's load the navigation's still)
      if (g && !engineOf(g).docLoadFired(nidOf(g.document))) hooksOf(g).abortDocumentTree(true);
      renavigateFrame(el, FC_NAV, false, null, undefined, undefined, true);
    }, 0);
  };

  // A connected `<iframe>` / `<frame>` fires `load` once its nested document is ready: where it has a URL to go to, its
  // document is built on an event-loop TASK as its container's document parses — HTML "navigate", whatever origin it is
  // of — so it loads, runs its scripts and fires its own window `load` (which is how a frame reports back, by
  // `parent.postMessage`) without the parent ever touching `contentWindow`, and then the element's `load` fires. A task,
  // not a microtask, so a self-referential frame enqueues its own build in its realm rather than recursing — bounded by
  // the nesting limit the engine answers past (navigables.rs `MAX_FRAME_DEPTH`). An about:blank / empty one fires its
  // `load` at once, its document made as its window is first read.
  // The container's `load` for the navigation under way — once per navigation, when, and its document built first where it
  // is built as it connects: the engine's (frame_navigation.rs `frameLoadBegin`), which hands back the run of its steps —
  // and what each of them does as it comes to run, the bindings running them by phase as its task, its load gate and its
  // microtask come (`frameLoadNext`): its document asked whether it may be unloaded on a task of its own — what its
  // handlers queue, a message to the page, runs with that document still the frame's, HTML's parallel steps going on
  // after it — then built under a load gate (the parent document's `load` waits for its FRAMES' DOCUMENTS: a load handler
  // reads `iframe.contentWindow.document`, form-data-set-usv), and again as late as its server took (`FRAME_LATER`), or
  // the document it leaves unloaded where none is built; then its `load`, after the build, whoever ran it — the page's
  // `load` flushing it ahead of the task, whose handler's message to the page comes after the `load` of its frame — and
  // any of them come to run while a build of the frame is under way held till it ends (`frameBuildEnd`).
  function maybeFireFrameLoad(el, initialInsertion = false) {
    const parts = dom.frameLoadBegin(el, initialInsertion, virtualNow(), subresourceHost);
    const step = parts[0], delay = parts[1], run = parts[2], source = parts[3];
    if (step === FRAME_LOAD_NONE) return;
    if (step === FRAME_LOAD_NOW) return frameLoadSteps(el, run, FRAME_PHASE_FIRE_NOW);
    if (step === FRAME_LOAD_TASK) {
      const fire = () => frameLoadSteps(el, run, FRAME_PHASE_FIRE);
      if (delay > 0) realmHooks.setTimeout(fire, delay);
      else platformMicrotask(fire);
      return;
    }
    if (step === FRAME_LOAD_BUILD) dom.frameLoadGate(el, run, loadGate(el, () => frameLoadSteps(el, run, FRAME_PHASE_BUILD), false), source);
    realmHooks.queueNavigationTask(() => frameLoadSteps(el, run, FRAME_PHASE_RUN), delay, source);
  }
  // Run `run`'s steps from `phase` on, as the engine hands them over.
  function frameLoadSteps(el, run, phase) {
    let answer = 0, later = 0;
    for (;;) {
      const next = dom.frameLoadNext(el, run, phase, answer, virtualNow());
      const what = next % 16, low = next % 256, arg = (next - low) / 256;
      phase = (low - what) / 16;
      answer = 0;
      switch (what) {
        case FRAME_STEP_ASK:
          answer = hostSteps.promptToUnloadFrame(arg) === 'canceled' ? 0 : 1;
          break;
        case FRAME_STEP_ABORT:
          hooksOf(realmGlobalOf(arg))?.abortDocumentTree(true);
          break;
        case FRAME_STEP_FINALIZE:
          frameNavigationFinalized(el);
          return;
        case FRAME_STEP_QUEUE:
          realmHooks.queueNavigationTask(() => frameLoadSteps(el, run, phase), 0);
          return;
        case FRAME_STEP_TAKE_GATE:
          takeLoadGate(arg);
          break;
        // Builds the realm, loads + runs the nested document and fires its window `load` (create_frame_realm) — the
        // returned cross-realm global discarded, so no handle to it lingers in this task's scope — or none yet: its
        // response that late (`frameLater`).
        case FRAME_STEP_BUILD_NOW:
          frameLater = 0;
          try { realmHooks.frameWindow(el, true); } catch (_) {}
          answer = later = frameLater;
          frameLater = 0;
          break;
        case FRAME_STEP_LATER:
          realmHooks.queueNavigationTask(subresourceGate(el, () => frameLoadSteps(el, run, FRAME_PHASE_BUILD), true, true, false, later), later);
          break;
        case FRAME_STEP_UNLOAD:
          if (realmHooks.framePrompted(el)) realmHooks.commitFrameNavigation(el);
          break;
        case FRAME_STEP_MICROTASK:
          platformMicrotask(() => frameLoadSteps(el, run, FRAME_PHASE_FIRE));
          return;
        case FRAME_STEP_FIRE: {
          const ev = new Event('load');
          containerLoad(el, ev, arg === 0);
          // (…`arg`: fired at once, inside the script that inserted it, `window.event` that script's again after it — else
          // left set to this load event for the rest of the current microtask checkpoint. A frame `load` is
          // event-loop-driven, so per DOM "inner invoke" the microtask checkpoint in "clean up after running script" runs
          // (the JS stack is empty) BEFORE the per-listener current-event restore — i.e. a promise continuation chained off
          // the load listener observes `window.event` (dom/events/Event-dispatch-throwing-multiple-globals). The runloop
          // clears it at the step boundary (= the next task), so a continuation resumed in a LATER task correctly sees
          // `undefined`; restoring synchronously here is wrong, and draining before restoring impossible — this runs inside
          // a checkpoint, where a nested drain no-ops.)
          if (arg === 0) realmHooks.currentEvent = ev;
          break;
        }
        case FRAME_STEP_PAY:
          frameLoadPaid(el);
          return;
        default:
          return;
      }
    }
  }
  // …and those held while a build of the frame was under way, run again as it ends.
  function frameBuilt(el) {
    const held = dom.frameBuildEnd(nidOf(el));
    if (held === undefined) return;
    platformMicrotask(() => {
      for (let i = 0; i < held.length; i += 2) frameLoadSteps(el, held[i], held[i + 1]);
    });
  }

  // The subresource work a document's `load` event WAITS FOR: its style sheets and its frames, each queued as a task, so
  // the window's `load` could otherwise beat a `<style>`'s (css/cssom/HTMLStyleElement-load-event) or land before a
  // frame's document exists at all (form-data-set-usv reads `iframe.contentWindow.document` from its load handler) — a
  // gate the engine keeps (load_gates.rs), run at most once by whoever gets there first: its own task, or the flush
  // `fireWindowLoad` runs, rather than draining the timer queue, which would advance the driver's lazy clock past a
  // DELAYED `setTimeout` the page queued while parsing — one a test may still want to observe the state before. (The
  // zero-delay ones do run with the load, as they do in a browser; the Ruby side drains them right after this fires —
  // `flush_page_init`.) What each runs is its gate's, handed back as it is taken.
  const runLoadGate = (id, work) => {
    try {
      work();
    } finally {
      dom.loadGateEnd(id);
      realmHooks.loadBlockerSettled();
    }
  };
  // Register work the document's `load` must not precede (`delayed`: a resource late as its server took — one the load
  // waits for all the same, `holds`: a script's fetch whose server takes its time), and return the thunk that
  // performs it.
  // (…a speculative fetch's, `speculative`, in turn as of its parse's beginning: timers.rs `SPECULATIVE`)
  // (…`due` how many ms after now its task is queued for: what a visit steps the event loop to, frame_navigation.rs
  // `loadDueIn`)
  function subresourceGate(el, run, delayed, holds = false, speculative = false, due = 0) {
    const id = loadGate(el, run, delayed, holds, speculative, due);
    return () => takeLoadGate(id);
  }
  // …as its number, and its work taken by it (a frame's build: `frameLoadSteps`).
  function loadGate(el, run, delayed, holds = false, speculative = false, due = 0) {
    return dom.loadGate(el ?? null, !!delayed, holds, speculative, run, due);
  }
  function takeLoadGate(id) {
    const work = dom.loadGateTake(id);
    if (work !== null) runLoadGate(id, work);
  }
  // …and the common case, where the work IS a task of its own.
  // (…`holds`: late as its server took, which the load waits for all the same)
  function subresourceLoadTask(el, run, delay, holds = false) {
    realmHooks.setTimeout(subresourceGate(el, run, delay > 0, holds, false, delay), delay);
  }
  // …and one of no element's, a `javascript:` URL's (url-parse.js) — and a font's download landing `due` ms from now, as
  // late as its server took, which the document's load waits for (font_files.rs; Chrome and Firefox fire a page's `load`
  // once the faces its text uses are in, csim-bench font7 `f11`, `g_*`: HTML lists no font, the browsers agree) — a
  // worker's a task of its own, no load to wait for it.
  realmHooks.loadGateTask = (run) => subresourceLoadTask(null, run, 0);
  // …and an element task of the engine's that the load waits for, `due` ms from now however late — an image's response
  // landing (image_requests.rs `queue_task`) — its gate's number, which its request's abort lets go of (image_requests.rs `drop_gates`).
  hostSteps.loadGateTask = (el, run, due) => {
    const id = loadGate(el, run, due > 0, true, false, due);
    realmHooks.setTimeout(() => takeLoadGate(id), due);
    return id;
  };
  // (…each one's task kept by its number, which its document's abort runs at once: `wakeFontLands`)
  const fontLands = new InternalMap();
  realmHooks.queueFontLand = (id, due) => {
    const land = () => {
      fontLands.delete(id);
      realmHooks.landFont(id);
    };
    if (realmHooks.isWorker) {
      realmHooks.setTimeout(land, due);
      return;
    }
    const run = subresourceGate(null, land, due > 0, true, false, due);
    fontLands.set(id, run);
    realmHooks.setTimeout(run, due);
  };
  // …the font downloads its document's abort cancelled (font_resolve.rs `fontFetchesAbort`), each landing at once as a
  // network error.
  function wakeFontLands() {
    const ids = dom.fontFetchesAbort(subresourceHost);
    for (let i = 0; i < ids.length; i++) {
      const wake = fontLands.get(ids[i]);
      if (wake !== undefined) queueResponseTask(wake, 0);
    }
  }

  // A `<link>`'s load as it is processed (HTML "fetch and process the linked resource") and a `<style>`'s for the sheet
  // it has (HTML "update a style block"): the engine's (link_loads.rs), each task of it queued and run here,
  // each of its steps taken as the engine answers it (`linkLoadSteps`).
  function maybeFireLinkLoad(el) {
    linkLoadSteps(dom.linkLoadBegin(nidOf(el), subresourceHost));
  }
  function maybeFireStyleLoad(el) {
    linkLoadSteps(dom.styleLoadBegin(nidOf(el), subresourceHost));
  }
  const linkLoadRun = (id) => linkLoadSteps(dom.linkLoadNext(id, subresourceHost));
  function linkLoadSteps(steps) {
    for (let i = 0; i < steps.length;) {
      switch (steps[i]) {
        case LINK_LOAD_FIRE:
          fireEvent(steps[i + 1], new Event(steps[i + 2] ? 'load' : 'error'));
          i += 3;
          break;
        case LINK_LOAD_REBUILD:
          try { rebuildCascade(); } catch (_) {}
          i += 1;
          break;
        case LINK_LOAD_END_BLOCK:
          endScriptBlockingSheet(steps[i + 1], steps[i + 2]);
          i += 3;
          break;
        case LINK_LOAD_QUEUE: {
          const id = steps[i + 1];
          realmHooks.setTimeout(() => linkLoadRun(id), steps[i + 2]);
          i += 3;
          break;
        }
        case LINK_LOAD_QUEUE_GATED: {
          const id = steps[i + 2];
          subresourceLoadTask(steps[i + 1], () => linkLoadRun(id), steps[i + 3], steps[i + 4]);
          i += 5;
          break;
        }
      }
    }
  }
  // …and, as its document aborts, the load tasks of the fetches that cancelled — a style sheet's, its `@import`s', a
  // modulepreload's: each a network error at once, not as late as its server would have answered — whichever of this and
  // its own time comes first running it.
  function wakeLinkLoads(ids) {
    for (let i = 0; i < ids.length; i++) {
      const id = ids[i];
      queueResponseTask(() => linkLoadRun(id), 0);
    }
  }
  // A document's style sheets that are blocking scripts (HTML "script-blocking style sheet set"): those its parser's
  // elements contribute (sheet_feed.rs `blocks_scripts`), each from as the parser builds it until its sheet is in — a link's
  // load task, a `<style>`'s `@import`s' — a script the parser runs waits on them (script_lists.rs `parserSheetWait`), and a parser's
  // `async` one waits, while the page parses, for those that blocked as it was prepared (`beginLanding`), run as a task of
  // its own once none does: after the parser that waited with it has gone on (Chrome and Firefox `css inl a.js-ran`,
  // rv-r13-probe `s4_base`). HTML's branch for such a script has no condition on style sheets, but saying nothing is no
  // rule that it must not wait, and where the spec does not say, the browsers decide: both hold a parser's `async` script
  // behind such a sheet (csim-bench r13s2 `rv_css_asy`, `ca3`), and neither an inserted one (rv-sh-probe
  // `q21_ins_during_sheet`: `ins i21.js-ran css`). One that came to block after the script was prepared they disagree on
  // (`ca4`: Chrome runs the script first, Firefox after the sheet), and that is left as the spec's text leaves it: it
  // holds back no script prepared before it.
  // …and, its task run, the scripts that waited on it run, those that wait on no other, in the order they landed — each a
  // task of its own (`queueReleased`), or, as the parser waits, once it has gone on (`runSheetWaitersParsed`).
  function endScriptBlockingSheet(el, seq) {
    queueReleased(dom.sheetBlockEnd(nidOf(el), seq));
  }
  function queueReleased(released) {
    for (let i = 0; i < released.length; i += 3) {
      const el = released[i], id = released[i + 1], run = () => landingSteps(el, id, LANDING_RELEASED);
      queueResponseTask(released[i + 2] ? subresourceGate(el, run, false) : run, 0);
    }
  }
  // (…one let go of as its document's parser waits — a task its wait ran, a sheet's — run once the parser has gone on: the
  // script it waited to run first, as the parser resumes from that wait before the event loop runs the next task; or
  // "the end", where it waited for none)
  function runSheetWaitersParsed() {
    const waiting = dom.sheetWaitersParsed();
    for (let i = 0; i < waiting.length; i += 2) landingSteps(waiting[i], waiting[i + 1], LANDING_RELEASED);
  }

  // (…and for a block updated while connected — its text changed — which the engine lists: mutation-observer.js
  // `engineWritten`)
  realmHooks.styleBlockUpdated = maybeFireStyleLoad;
  // True only while `loadDocument` is grafting the parsed HTML
  // skeleton onto the live document. Suppresses `maybeRunScript` for
  // parse-time `<script>` tags — the parser runs each at its end tag
  // (`onScript`), and `theEnd` the deferred rest. Once grafting ends, dynamic appends
  // (chunk loaders doing `head.appendChild(script)` mid-evaluation)
  // run via `maybeRunScript`: inline scripts synchronously, external
  // scripts deferred to a task (see maybeRunScript).
  let __inHTMLGrafting = false;
  // (…none while a task runs beneath it — the event loop ticked by a server's sleep in a fetch the parse made, a style
  // sheet's: a script that task inserts runs as it would anywhere, where it was left for "the end" — which a `stop()` in
  // that task means never comes — Chrome and Firefox `stopped csserr i.js-ran`, rv-r13-probe `s4_stopwait`)
  realmHooks.leaveGraft = () => {
    if (!__inHTMLGrafting) return false;
    __inHTMLGrafting = false;
    return true;
  };
  realmHooks.reenterGraft = () => { __inHTMLGrafting = true; };
  // Chunk loaders await the `<script>` element's `load` event to resolve the
  // dynamic-import Promise that triggered the append; for an external script
  // that `load` fires from the deferred task, settled by the settle/drain loop.
  // (…one from an external file, as it was prepared: a script that took its own `src` away as it ran fires it all the same,
  // Chrome and Firefox alike. An EMPTY src is a script that fires its `error` — `prepareScript`'s PREPARE_ERROR.)
  function dispatchScriptLoad(el, ok) {
    if (!scriptFlag(el, SCRIPT_FROM_EXTERNAL_FILE)) return;
    fireEvent(el, new Event(ok ? 'load' : 'error'));
  }

  // HTML "execute the script element": the value `document.currentScript` takes
  // while `el` runs. It's the executing element for a script in a document tree,
  // but null when the element's root is a shadow root (currentScript is only set
  // for a script in a document tree; Document-prototype-currentScript). Computed
  // at execution time — a script removed from its shadow tree before it runs is
  // no longer shadow-rooted, so currentScript becomes the element.
  function currentScriptFor(el) {
    const root = el && relativeOf(el, RELATIVE_ROOT);
    return (root && isShadowRoot(root)) ? null : el;
  }

  // HTML "execute the script element" steps 4 and 6: a script from an external file — or a module — runs with its
  // document's ignore-destructive-writes counter raised, a `document.write` it makes with no insertion point ignored
  // rather than opening (wiping) the document (document_state.rs `ignoreDestructiveWrites`).
  function ignoringDestructiveWrites(doc, run) {
    const nid = doc ? nidOf(doc) : -1;
    if (!(nid >= 0)) return run();
    dom.ignoreDestructiveWrites(nid, true);
    try { return run(); } finally {
      dom.ignoreDestructiveWrites(nid, false);
    }
  }

  // An external script's `sourceMappingURL` (`url`, null for none: script.rs `scriptEnter`), kept by its label in the main
  // realm for the host's stack annotation (stack_resolver.rb, `sourceMapOf`) — a copy of the URL, none of its text.
  function noteSourceMap(label, url) {
    const NS = hostNamespace, main = NS.contextOf(globalThis) === 0 ? globalThis : NS.contextGlobal(0);
    const maps = (hooksOf(main).sourceMaps ??= new InternalMap());
    if (url === null) maps.delete(label);
    else maps.set(label, url);
  }
  hostSteps.sourceMapOf = (label) => realmHooks.sourceMaps?.get(String(label)) ?? null;
  // HTML "execute the script element" for the classic script `el` whose source text is `body`: `url` the URL of the
  // external file it came from as it was prepared (what an exception thrown in it reports as its file), null for an
  // inline one, which runs as `inline://<hash>`. `document.currentScript` is it while it runs (`currentScriptFor`: null
  // in a shadow tree), which webpack / embroider bundles read their public path from, and is restored after so
  // unrelated callers see the spec-default null; a script from an external file runs with its document's
  // ignore-destructive-writes counter raised, a `document.write` with no insertion point ignored, not opening the
  // document — what its run's microtasks write too; a throw is reported (`report`) while currentScript still points at
  // it (Document.currentScript script-window-error). Where it runs from an empty JS stack — the parser's, or a task's
  // (`fromEmptyStack`) — and no other script is running beneath it (a `document.write`'s parser runs one inside the
  // script that wrote it, a frame built under its parent's script that one's: webidl.js `scriptOnStack`), "clean up
  // after running script" performs a microtask checkpoint before currentScript is restored, so a microtask it queued
  // (`Promise.resolve().then`, `queueMicrotask`) observes it (Document.currentScript "microtask") and runs before its
  // `load`; the checkpoint drains Promise continuations and the microtask-scheduled MutationObserver / slotchange
  // delivery, not timers, rAF or fetches.
  let scriptDepth = 0;
  function executeClassicScript(el, body, url, fromEmptyStack, report = reportScriptError) {
    // (…what it runs as — its URL, an inline one's named by its text and the line of its document it begins on — the
    // referring script an `import()` it makes is of, and its source map: script.rs `scriptEnter`)
    const entered = dom.scriptEnter(nidOf(el), body, url), label = entered[0], referring = entered[1];
    const doc = globalThis.document;
    const prevCurrent = doc && currentScriptOf(doc);
    if (doc) setCurrentScript(doc, currentScriptFor(el));
    if (url !== null) noteSourceMap(label, entered[2]);
    // (…its realm the entry realm while it runs — HTML "prepare to run script": a script a parent's listener appends to a
    // frame, or one an opener writes into a pop-up, its own document's: navigables.rs `entryRealm`)
    const run = () => {
      scriptDepth++;
      const entry = dom.enterRealm(realmHooks.realmId());
      try {
        runScript(label, body, referring);
      } catch (e) {
        report(e, url ?? realmURL());
      } finally {
        dom.exitRealm(entry);
        scriptDepth--;
        if (fromEmptyStack && scriptDepth === 0 && !scriptOnStack()) {
          try { const y = hostSteps.yield; if (y) y(); } catch (_) {}
        }
      }
    };
    try {
      if (url !== null) ignoringDestructiveWrites(nodeDocumentOf(el), run);
      else run();
    } finally {
      if (doc) setCurrentScript(doc, prevCurrent);
    }
  }
  // …its throw's report: HTML "report the exception" — the `error` event at the window, the console where no listener
  // cancelled it — where the exception carries no location of its own (a SyntaxError its text threw as it compiled),
  // the script's `filename`: its URL, an inline one's its document's.
  function reportScriptError(e, filename) {
    try { realmHooks.reportScriptError(e, filename); } catch (_) { logThrew('dynamic script', e); }
  }
  // Execute a dynamic external script's already-fetched body, from the deferred task below (never synchronously) — and
  // `load`, whatever it threw: HTML "execute the script element" fires it for a script from an external file once it
  // has run (`error` is a failed fetch's).
  function runDeferredExternalScript(el, body, url) {
    executeClassicScript(el, body, url, true);
    dispatchScriptLoad(el, true);
  }

  // (…whether script of the page's runs beneath the host now: webidl.js `scriptOnStack`, what a server's `sleep` asks)
  hostSteps.scriptOnStack = () => scriptOnStack();
  // (…and real time just past none of the page's script time: a server's sleeps the host counted — agent_clock.rs
  // `agentExcuse`)
  hostSteps.agentExcuse = (ms) => dom.agentExcuse(ms);
  // (…and the clock a navigation offered to a service worker is timed on: agent_clock.rs)
  hostSteps.navigationClock = () => dom.navigationClock();
  hostSteps.navigationAnswered = (at) => dom.navigationAnswered(at);
  // The scripts whose landing the page waits for — its `async` ones, those it inserted (script_lists.rs `scriptsPending`):
  // what the host's boot drain runs the event loop for, so the app's chunk-loader chain finishes before a test interacts.
  hostSteps.pendingExternalScriptCount = () => dom.scriptsPending();
  // …and how many ms after now the earliest work the document's load still waits on is due — its own or a frame's,
  // however deep, -1 for none (frame_navigation.rs `loadDueIn`): what a visit steps the event loop to before it returns
  // (browser.rb `await_document_load`).
  hostSteps.loadDueIn = () => dom.loadDueIn();
  // …and whether that load waits on an image fetch a host thread is making (frame_navigation.rs `loadWaitsOnImages`).
  hostSteps.loadWaitsOnImages = () => dom.loadWaitsOnImages();
  // A controlled document's external classic script routed through its service
  // worker (destination 'script'), synchronously — shared by the parse-time
  // (runPrepared) and dynamic-insertion (maybeRunScript) paths. Returns
  // {body} for a served script, {blocked: true} for a networkError respondWith,
  // null for no interception (→ the plain network fetch), or the request's time with the worker for one it let through (→
  // the network's too): sw-client.js `answeredInPlace`.
  // (…its request the engine's `plan` of it: subresource_plan.rs — referred by `referrer` where it names one of its own,
  // a CSS image's sheet's location, else its document)
  function swFetchSubresource(absUrl, plan, binary, integrity, referrer = null) {
    const swCtrl = serviceWorkerFor(absUrl, plan);
    if (!swCtrl) return null;
    // (…referred by its document's referrer source where it names none of its own: a srcdoc document's its container's)
    const client = dom.swRequestClient(), href = referrer || client[3] || '';
    try {
      return answeredInPlace(() => hostObject.swScriptFetch({
        __proto__: null,
        worker: swCtrl,
        url: absUrl,
        clientId: swClientIdOf(),
        referrer: href,
        plan,
        binary: binary === true,
        integrity: integrity || '',
        referrerPolicy: dom.requestReferrerPolicy(plan),
        client
      }));
    } catch (_) { return null; }
  }
  // A controlling service worker's synchronous answer to a subresource request, its request the engine's `plan` of it
  // (subresource-host.js `H_SW_ANSWER`, which the engine's sheet and media fetches ask): {body}|{bytes (binary)}|
  // {blocked}|null.
  realmHooks.swFetchDest = function (absUrl, plan, binary, referrer = null, integrity = '') {
    return swFetchSubresource(absUrl, plan, binary, integrity, referrer);
  };
  // A dynamically inserted script, its fetch begun as it is prepared, what it runs by (`url`, `text`: script.rs
  // `prepareScript`) fixed then — landing as a task of its preparation-time document's, of that document's realm, whichever
  // realm's script put it there: a network's time away from its insertion, behind the tasks due with it (timers.rs
  // `BEHIND`), and again as much later as its server took — the event loop running on meanwhile, a timer it set, a `stop()`:
  // Chrome and Firefox, csim-bench r13 `z3_dyn_after`, `p_dyn_inorder`. Its landing the engine's (`beginLanding`).
  function insertedScript(el, module, url, text) {
    const doc = nodeDocumentOf(el);
    if (doc !== globalThis.document) {
      const NS = hostNamespace;
      return hooksOf(NS.contextGlobal(NS.contextOf(doc))).insertedScript(el, module, url, text);
    }
    beginLanding(el, dom.insertedScriptBegin(nidOf(el), module, url, text, subresourceHost));
  }
  realmHooks.insertedScript = insertedScript;
  // A script's landing (script_lists.rs), `id` (0 for none): the fetch of the script `el` landing as a task, the parser's —
  // deferred, `async` or fetchless — or an inserted one's, classic or module.
  // Its steps are the engine's, each as its task comes (`landingSteps`): queued as it began, behind the tasks due with it,
  // and — where its server took time (script_fetch.rs `scriptFetchDue`) — again that much later, its turn kept: the event
  // loop's order decides it, never real time; a load gate where its document's load is still to come, as the load waits
  // for an inserted or an `async` script (HTML "the end") — not a deferred one, which "the end" itself waits for — run
  // ahead of the load in the order of their tasks (load_gates.rs `flush`: Chrome and Firefox `inl dcl a.js dy.js`, csim-bench
  // r13 `y_dynasync_false`), one waiting on its server as its task comes; woken as its document aborts (HTML "abort a
  // document" cancels its fetch, a network error at once: Chrome `stopped se t50`, r13 `rv2_stopins`; Firefox fires it
  // later — `wakeLandings`). Landed, it waits on the style sheets that blocked scripts as it was prepared (`endScriptBlockingSheet`);
  // then an `async` one runs, "the end"'s list running it, an inserted one as soon as it can, or — of `async` false — in
  // HTML's "list of scripts that will execute in order as soon as possible", each only once those before it have, and
  // none where its document was aborted before its turn came ("discarding any tasks queued"), nor where it moved to
  // another document ("execute the script element" step 2: Chrome no event, Firefox `error`).
  function beginLanding(el, id) {
    if (id !== 0) landingSteps(el, id, LANDING_BEGUN);
  }
  // Run the landing `id`'s steps from `phase` on, as the engine hands them over (script_lists.rs `scriptLandingNext`).
  function landingSteps(el, id, phase) {
    for (;;) {
      const next = dom.scriptLandingNext(id, phase, subresourceHost);
      if (next === undefined) return;
      const step = next[0], what = step % 16;
      switch (what) {
        case LAND_QUEUE: {
          const task = () => landingSteps(el, id, LANDING_TASK), late = (step & QUEUE_LATE) !== 0, speculative = (step & QUEUE_SPECULATIVE) !== 0;
          const run = step & QUEUE_GATED ? subresourceGate(el, task, late, late, speculative, next[1]) : task;
          if (step & QUEUE_TIMER) realmHooks.setTimeout(run, next[1]);
          else queueResponseTask(run, next[1], speculative);
          return;
        }
        case LAND_RUN:
          runListedScript(el);
          return;
        case LAND_FAILED:
          dispatchScriptLoad(el, false);
          return;
        case LAND_EXECUTE:
          runLanded(next[1]);
          return;
        // (…the list gone on with however the one run ended, a loop of them — no frame of the stack per script of a long
        // chain landing together — a throw of the driver's own reported for the script it was running, the next run all
        // the same; a page script's own throw reported as it ran: `executeClassicScript`, `runModuleScript`)
        case LAND_EXECUTE_IN_ORDER:
          try { runLanded(next[1]); } catch (e) { logThrew('script of the in-order list', e); }
          phase = LANDING_IN_ORDER;
          break;
        default:
          return;
      }
    }
  }
  // …and an inserted one's script, as it landed (`scriptLandingTake`): its classic script's text run, its `load` or its
  // `error`, its module script run — or nothing, where it moved to another document or its document was aborted since.
  function runLanded(id) {
    const taken = dom.scriptLandingTake(id, subresourceHost);
    if (taken === null) return;
    const el = taken[0], what = taken[1];
    switch (what) {
      case RUN_CLASSIC: return runDeferredExternalScript(el, taken[2], taken[3]);
      case RUN_LOADED: return dispatchScriptLoad(el, true);
      case RUN_ERROR: return dispatchScriptLoad(el, false);
      case RUN_MODULE:
        try { runModuleScript(el, taken[2]); } catch (_) { dispatchScriptLoad(el, false); }
        return;
      default:
    }
  }
  // …and those waiting on their servers as the document aborts: queued at once, each.
  function wakeLandings() {
    const woken = dom.scriptLandingsWake();
    for (let i = 0; i < woken.length; i += 2) {
      const el = woken[i], id = woken[i + 1];
      queueResponseTask(() => landingSteps(el, id, LANDING_TASK), 0);
    }
  }
  // …an empty `src` a failed load, its `error` on a task: not the element's text run.
  function queueScriptError(el) {
    realmHooks.setTimeout(() => dispatchScriptLoad(el, false), 0);
  }
  function maybeRunScript(el, by = BY_SCRIPT) {
    // HTML "prepare the script element" — the engine's (script.rs `prepareScript`): an empty one is not yet prepared (text
    // appended later prepares it again, Node-appendChild-text-in-script), and one it prepares is "already started" from
    // there, and no script of the after-parse pass's (`SCRIPT_RUN`): only the PARSER's scripts belong to "the end" — a
    // loader snippet's injected script ran on insertion and AGAIN there. (…and the parser's import map, at its end tag: `by`
    // it) What it runs by — its URL, its text — fixed as it is prepared. After the load a frame it took the place of let go.
    removedFramesSettled();
    const prepared = dom.prepareScript(nidOf(el), by), action = prepared[0], url = prepared[1], text = prepared[2];
    switch (action) {
      case PREPARE_ERROR: return queueScriptError(el);
      case PREPARE_IMPORT_MAP: return registerImportMap(el);
      // A module script loads and evaluates its graph on a later task, its `load` or `error` fired then.
      case PREPARE_MODULE: return insertedScript(el, true, url, text);
      // An external classic one is force-async: it runs on a task of its own, never inside the insertion —
      // `document.currentScript` its own body's alone (Document-prototype-currentScript), a chunk loader's
      // `onload`-resolved import settling a task later rather than re-entrantly mid-insertion — and a removal after its
      // preparation cancels nothing. An inline one runs at once, inside the script that inserted it. (The original document
      // parse's run via `theEnd`; this path is for dynamically inserted ones.)
      case PREPARE_CLASSIC:
        if (url === undefined) executeClassicScript(el, text, null, false);
        else insertedScript(el, false, url, undefined);
        return;
      default:
    }
  }

  // The events that PREPARE a connected, not-already-started, non-parser-inserted <script> (HTML "prepare the
  // script element" triggers): its children changed — `s.appendChild(textWithCode)` or setting its `text` /
  // `textContent` runs `s` synchronously (Node-appendChild-text-in-script / three-scripts / script-in-script) — and a
  // `src` attribute set where it had none. The DOM primitives call this after either. Gated like maybeRunScript: not
  // during the initial parse graft (`theEnd` owns that ordering).
  realmHooks.prepareScript = function (el) {
    if (!__inHTMLGrafting && el && isScriptElement(el)) maybeRunScript(el);
  };

  // ── The interface objects on the global ────
  // (…each generated interface's its binding's to expose as it is made; here the element interfaces', the Window's and the
  // legacy factory functions')
  installDomClassAliases({ Element });
  prepareWindowInterface();

  // The documents a navigation response loads as besides an HTML one (mime.rs `document_kind`): an XML document, and a
  // text document — text/plain, text/css, a script's or JSON's type — whose text the HTML parser takes as a `<pre>`'s,
  // VERBATIM (HTML "load a text document": html_parse.rs `ParseStart::plaintext`), so character references (`&#601;`)
  // and tags stay literal in `body.textContent` (the form-submission charset tests echo the request body and read it
  // back) and EVERY newline is kept (a routed direct.txt body "Network\n" reads back with its trailing newline).

  // The window of an `<iframe>` / `<frame>`, its document made as it is needed — a realm the host builds of the response
  // its srcdoc or src comes to — or null: none past the nesting limit (frame_response.rs).
  // `commit`: the build a frame's navigation is waiting for (`frameLoadSteps`), where the frame's realm is still its old
  // document's — unloaded once the response is in (`realmHooks.commitFrameNavigation`); any other caller reads that window.
  // What a build makes of its frame's response (frame_response.rs `frameResponse`): the document it answers; none yet,
  // its navigation parked on a service worker still activating; none at all, a response that makes no document leaving
  // the frame at the one it is at.
  // …or none yet, its response in that many milliseconds from now, as its server took them (`FRAME_LATER`): a commit's
  // build, which its task makes again then (`frameLater`).
  // …or none yet, a network error's, made as its window is first read (`FRAME_ERROR`): the navigation committed now all
  // the same, the document it leaves unloaded.
  let frameLater = 0;
  // (…`blank`: made at its initial about:blank whatever its attributes say, a `javascript:` URL they give it to run in it)
  realmHooks.frameWindow = function (frameEl, commit = false, blank = false) {
    const plugin = !!frameEl && isPluginElement(frameEl);
    if (!frameEl || !(plugin || isFrameElement(frameEl))) return null;
    // Per-iframe realm already built → its global is the frame window.
    const realm = frameRealmOf(frameEl);
    if (realm != null && !(commit && frameNavHas(frameEl, FN_COMMIT_PENDING))) {
      try {
        return hostNamespace.contextGlobal(realm);
      } catch (_) {
        // The realm was disposed — the frame's containing document navigated
        // away / was discarded (its teardown, dom-nodes.js `tearDown`, disposes
        // descendant realms). A reference still held to this detached frame
        // reads a null browsing context rather than throwing "unknown context".
        return null;
      }
    }
    // (…an `<object>`'s or an `<embed>`'s navigable made of its resource's response, by the build that waits for it alone)
    if (plugin && !commit) return null;
    // HTML's iframe post-connection steps return first where the container's node document has no browsing context: no
    // window to build — a document made with none (createHTMLDocument's, a DOMParser's, an XHR's), or a navigated frame's
    // still held by a script, which HTML destroys as its navigable goes on (its browsing context set to null; with no
    // back/forward cache here, a document not fully active is always one of these), whose host went with it. Its
    // contentWindow null (a navigated frame's document's, in Chrome and Firefox: measured).
    if (!dom.documentFullyActive(nidOf(nodeDocumentOf(frameEl)))) return null;
    // Re-entrancy guard: building this frame's realm can, as a side effect, read
    // a property that resolves back to this same frame's contentWindow (e.g. an
    // enumeration of the parent document that touches the frame's own name),
    // which would call realmHooks.frameWindow(frameEl) again before its realm is
    // set — an unbounded rebuild loop. A re-entrant call during
    // the build returns null (the realm isn't ready yet) instead of recursing.
    // (…a mark the engine clears where a termination skips the `finally` below: unload_walks.rs `end_left_open_since`)
    if (!dom.frameBuildBegin(nidOf(frameEl))) return null;
    // Any build that gets past the SW-activation defer below clears the shelved
    // marker — a deferred frame whose src is REASSIGNED (re-navigation to an
    // out-of-scope URL, or to srcdoc) must not keep suppressing its element
    // `load` in the connect path. The defer re-sets it.
    setFrameNav(frameEl, FN_DEFERRED_SW, false);
    try {
    // (…its document asked first whether it may be unloaded, where it still is to be, before anything is fetched: a frame a
    // handler of it removed goes no further — but a plugin's as its resource's response makes a document, HTML navigating
    // it to that response, and destroying its navigable for any other with nothing asked or unloaded)
    const resource = frameNavHas(frameEl, FN_RESOURCE_NAV);
    if (commit && !resource && !realmHooks.framePrompted(frameEl)) return null;
    // The response its document is made of — where it loads it from, what that says of the document, its origins and
    // sandboxing flags — the engine's (frame_response.rs `frameResponse`), the network's chain the host's: its initial
    // about:blank document's where the build its navigation queued has not run yet (`FN_BUILD_QUEUED`), that build
    // committing over it — HTML navigates the frame in parallel, its window the initial one's until the response is in.
    const initial = !commit && realm == null && frameNavHas(frameEl, FN_BUILD_QUEUED);
    // (…and where lazy loading put that navigation off, whose build commits over it once it has begun — not one under way since
    // before, its `load` owed)
    const putOff = realm == null && frameNavHas(frameEl, FN_PUT_OFF) && !frameNavHas(frameEl, FN_LOAD_OWED);
    const answer = dom.frameResponse(frameEl, subresourceHost, initial || putOff || blank, commit);
    if (answer[0] === FRAME_DEFERRED) return null;
    if (answer[0] === FRAME_LATER) {
      frameLater = answer[1];
      return null;
    }
    if (answer[0] === FRAME_KEPT) return realm == null ? null : hostNamespace.contextGlobal(realm);
    if (answer[0] === FRAME_ERROR) {
      if (frameNavHas(frameEl, FN_COMMIT_PENDING) && !realmHooks.commitFrameNavigation(frameEl, false)) return null;
      dom.frameSrcdocCommits(nidOf(frameEl));
      return null;
    }
    if (answer[0] === FRAME_PLUGIN) {
      pluginShows(frameEl, answer[1]);
      return null;
    }
    // (…the document the realm loads, as the host takes it: v8_runtime.rb `create_frame_realm` — what the container gives it
    // added below)
    const load = answer[2];
    if (commit && resource && !realmHooks.framePrompted(frameEl)) {
      supersedeFrameNavigation(frameEl);
      frameNavigationFinalized(frameEl);
      dom.pluginDocumentMade(nidOf(frameEl));   // (…sized by the document it keeps)
      return null;
    }
    if (answer[1] & PLUGIN_FALLBACK_CHANGED) processNestedPlugins(frameEl);
    // A javascript: URL navigating a frame that has a document — its initial about:blank, made as its window was read —
    // is evaluated in that document (HTML "navigate" → "evaluate a javascript: URL"): no commit, its content, listeners
    // and Window kept, a string result the markup of the document that replaces it (Chrome: what the parent wrote into it
    // stays for `javascript:void 0`).
    if (realm != null && load.jsUrlSource != null && frameNavHas(frameEl, FN_COMMIT_PENDING)) {
      const win = hostNamespace.contextGlobal(realm);
      const steps = stepsOf(win);
      let result = steps.evaluateJavascriptSource(load.jsUrlSource);
      // (…and those of the ones navigated to since, till one makes a document: frame_navigation.rs `hold_javascript`)
      const held = dom.takeHeldJavascript(nidOf(frameEl));
      for (let i = 0; i < held.length && typeof result !== 'string'; i++) result = steps.evaluateJavascriptSource(held[i]);
      if (typeof result !== 'string') {
        setFrameNav(frameEl, FN_COMMIT_PENDING, false);
        return win;
      }
      // (…as bytes, by the realm's own encoder, which no page can replace)
      load.body = new TextEncoder().encode(result);
      load.init.content_type = 'text/html;charset=utf-8';
      load.jsUrlSource = null;
      // (…whether its result's document keeps the Window asked again: the script may have written the document — no
      // longer its initial about:blank — or set `document.domain`)
      load.keepsWindow = steps.keepsWindowFor(load.url, null, load.init.origin ?? undefined);
    }
    // The response is in: the document the frame is navigating away from is unloaded now (HTML: once the navigation's
    // response is in, before the new document is created), and a frame a handler of its removed takes none — its Window
    // kept, where that document is its initial about:blank and the response's of its origin (HTML "create and initialize
    // a Document object": frame_response.rs `keepsWindow`), for the new document to load into (`reuseFrameRealm`).
    const committing = frameNavHas(frameEl, FN_COMMIT_PENDING);
    const keeps = committing && realm != null && load.keepsWindow && typeof hostObject.reuseFrameRealm === 'function';
    if (committing && !realmHooks.commitFrameNavigation(frameEl, keeps)) return null;
    if (!initial) dom.frameSrcdocCommits(nidOf(frameEl));

    // Real nested browsing context: a separate realm (own global + intrinsics)
    // built by the host, running the frame's own scripts. The frame window is
    // that realm's global; cross-realm refs (`frames[i].DOMParser` / `.Function`
    // / `.onerror`) resolve per spec because each realm is distinct.
    if (typeof hostObject.createFrameRealm === 'function') {
      // The realm that owns this iframe — `realmHooks.frameWindow` runs in it, so
      // `contextOf(globalThis)` is the parent's context id. Passing it lets
      // `create_frame_realm` wire `window.parent` / `window.top` to the TRUE
      // parent (not unconditionally the main frame) BEFORE the frame's scripts
      // run, so a nested frame's load-time `window.parent.document` is correct
      // (Capybara's nested close-frame fixtures depend on this).
      const parentId = realmHooks.realmId();
      // The container itself (its nid): create_frame_realm links the new realm to its
      // navigable BEFORE the document loads (navigables.rs) — its `window.name`, the
      // name the navigable has (its container's `name` the first time), and its
      // `frameElement` already there for a load handler that identifies itself by
      // either (declarative-shadow declarative-child-frame).
      // …and what the container gives the document, measured HERE, in the parent realm (`frameSeed`) — a new realm's
      // linked to the frame's container (`container`), a kept one's already the active document of its navigable.
      const seed = frameSeed(frameEl);
      load.parent = parentId;
      load.margins = seed.margins;
      if (!keeps) load.container = nidOf(frameEl);
      const id = keeps ? hostObject.reuseFrameRealm(realm, load) : hostObject.createFrameRealm(load);
      if (id != null) {
        const win = hostNamespace.contextGlobal(id);
        if (plugin) dom.pluginDocumentMade(nidOf(frameEl));
        // (…its navigable's initial about:blank, made for a navigation whose response is not in yet: what that
        // navigation, to a document of its origin, keeps the Window of — `keepsWindow`. KNOWN GAP: the initial
        // about:blank of a frame with no URL to go to, whose load fired as it was inserted, is not marked so, its Window
        // made anew by a later navigation, where HTML keeps it: Chrome 156 and Firefox 159 make a new one too, measured
        // 2026-11-01, and keeping it here would keep its Document object as well — the gap CLAUDE.md lists — which
        // `Window-document.html` and the per-document `history` / `customElements` tests hold to be a new one.)
        if (initial) setFrameNav(frameEl, FN_COMMIT_PENDING, true);
        if (initial || putOff) hooksOf(win).markInitialAboutBlank();
        // (its origin is seeded INSIDE create_frame_realm before the frame's
        // document loads — document_init.rs `documentCreate` — so load-time scripts read
        // the right self.origin; nothing to set here.)
        return win;
      }
    }

    return null;

    } finally { frameBuilt(frameEl); }
  };

  // Replay the frame builds this realm parked on a still-activating service worker
  // (the {deferred} branch above). Broadcast by the host when the activation state
  // changed — the worker activated, died, or its scope was unregistered — and run in
  // a task of its own: the broadcast arrives mid-drain, where a synchronous realm
  // build re-enters the engine (the same reason WindowClient.navigate is queued).
  // A frame that navigated/built by other means meanwhile is skipped; one whose
  // scope is STILL activating (a different worker) simply re-defers.
  hostSteps.swRetryDeferredNavs = function () {
    // (…the engine's, in the order they were parked, each parked until its replay runs: frame_navigation.rs
    // `takeSwDeferredFrames`, `swDeferredReplays`)
    const els = listMap(dom.takeSwDeferredFrames(), (nid) => dom.nodeOf(nid));
    if (!els.length) return;
    realmHooks.setTimeout(() => {
      for (let i = 0; i < els.length; i++) {
        const el = els[i];
        if (el && dom.swDeferredReplays(nidOf(el))) {
          try { maybeFireFrameLoad(el); } catch (_) {}
        }
      }
    }, 0);
  };

  // The editing host the node of a selection's place is in, or null.
  const hostHolding = (node) => contenteditableHost(nodeTypeOf(node) === NODE_ELEMENT ? node : parentNodeOf(node));
  // Whether the selection of `held` is anchored in an editing host other than `host`.
  const anchoredOutOf = (host, held) =>
    held !== null && hostHolding(dom.rangeContainer(held, realmHooks.selectionBackward() ? RANGE_END : RANGE_START)) !== host;
  // A window realm's own state, made when the realm is (`V8Runtime#init_realm`), not in the snapshot it is made from — a
  // worker's realm is made from the same one: the Window's members (window.js), and its document — the html/head/body
  // skeleton every load grafts onto — whose nodes are made through the engine's node constructor (`__dom.NodeBase`,
  // which exists from the realm on), so even the skeleton is a wrapper of a handle; in the handle registry, which Ruby
  // finds a node by.
  // …and its cross-origin isolated capability (`isolated`: platform-globals.js `setCrossOriginIsolated`); and what of its
  // interfaces it makes as a page first reaches them (the SVG element interfaces, CSSStyleProperties' attributes).
  hostSteps.initRealm = function (isolated) {
    setCrossOriginIsolated(isolated);
    const document = createWindowDocument();
    holdRealmDocument(document);
    installWindowInterface(document);
    realmHooks.installLazyInterfaces();
    installLazyPropertyAttributes();
  };
  // The mouse pointer's gestures — a move to `n`, a press there, a release — played as the engine sequences them (pointer.rs
  // `MousePointer`): which event, at what, with which button, buttons and count, and whether at all, and the press's default
  // actions, all decided there; each step taken here as it says, its event fired at the pointer's point `point` (client and
  // screen coordinates, the keys held), and whether that was canceled told back. Its answer: whether the press's default
  // action was prevented (POINTER_PRESS_PREVENTED). `aimed` is the element a WebDriver element click presses.
  // (…a move told first in the documents of the frames it crosses: `crossFrames`)
  function playPointer(phases, n, point, button = 0, detail = 1, aimed = null) {
    if (n && (phases & POINTER_MOVE) !== 0) crossFrames(n, (phases & POINTER_INTO_FRAME) !== 0, point);
    let step = dom.pointerGesture(phases, n ? nidOf(n) : -1, button, detail, point.clientX, point.clientY, heldModifiers(point), aimed ? nidOf(aimed) : -1);
    while (typeof step === 'object') step = step[0] === DRAG_BEGIN ? beginDrag(step) : dom.pointerNext(pointerStep(step, point), selectedAsPressed(step[0]));
    return step;
  }
  // (…what is selected, for the steps of a press that ask it: whether the press is on that)
  function selectedAsPressed(kind) {
    if (kind !== PRESS_CARET && kind !== SELECTED) return undefined;
    const held = realmHooks.selectionRange();
    if (held === null || dom.rangeCollapsed(held)) return undefined;
    if (kind === SELECTED) ensureLayout(LAY_OUT_SHOWN);
    return realmHooks.selectionState();
  }
  realmHooks.playPointer = playPointer;
  // The pointer coming to `n` at `point`: into this document's frame, where it is in one the pointer was not over yet, from
  // the document around that — and out of the documents of the frames it was in (`into`: but the one `n` is), innermost
  // first, each before this one's own events (Chrome 159; Firefox 162 has every pointer event before the mouse's).
  function crossFrames(n, into, point) {
    const outside = dom.pointerOutside(point.clientX, point.clientY);
    if (outside !== undefined) hooksOf(parentWindow())?.playPointer(POINTER_MOVE | POINTER_INTO_FRAME, realmHooks.frameContainer, pointAt(outside[0], outside[1], point));
    const left = dom.pointerLeaves(nidOf(n), into, point.clientX, point.clientY);
    if (left === undefined) return;
    for (let i = 0; i < left.length; i += 3) {
      hooksOf(realmGlobalOf(left[i]))?.playPointer(POINTER_LEAVE, null, pointAt(left[i + 1], left[i + 2], point));
    }
  }
  // (…an event `[kind, type, target, relatedTarget, button, buttons, detail, pressure, flags]`, BUBBLES 1 | CANCELABLE 2 —
  // a PointerEvent, a `pointermove` or a `pointerrawupdate` the trusted one with its coalesced events, or a MouseEvent;
  // whether it was canceled)
  function pointerStep(step, point) {
    const kind = step[0], target = kind <= FIRE_MOUSE ? step[2] : step[1];
    switch (kind) {
      // (…a drag the pointer is making: drag.js)
      case FIRE_DRAG:
      case INSERT_DROPPED:
      case DRAG_END:
        return dragStep(step, point);
      case FIRE_POINTER:
      case FIRE_MOUSE: {
        const type = step[1], flags = step[8];
        const init = {
          __proto__: null, ...point, bubbles: (flags & 1) !== 0, cancelable: (flags & 2) !== 0, relatedTarget: step[3],
          button: step[4], buttons: step[5], detail: step[6], movementX: step[9], movementY: step[10]
        };
        let ev;
        if (kind === FIRE_MOUSE) ev = new MouseEvent(type, init);
        else if (type === 'pointermove' || type === 'pointerrawupdate') ev = trustedPointerMove(type, target, pointerEventInit(init, step[7]));
        else ev = new PointerEvent(type, pointerEventInit(init, step[7]));
        try { dispatchEventForUserAction(target, ev); } catch (_) {}
        return eventState(ev).canceled;
      }
    }
    // (…a step's own throw — a focus listener's — ends nothing of the gesture's: the events after it are fired all the same)
    try {
      switch (kind) {
        // (…a press's focus: what it focuses, pointer-driven — no ring — the engine's, focus_update.rs `press_focus`)
        case PRESS_FOCUS:
          // (…its answer, and a caret's, whether the focus moved the selection: into an editing host it had none in)
          if (nidOf(target) != null) {
            const held = realmHooks.selectionRange();
            dom.pressFocus(nidOf(target));
            return realmHooks.selectionRange() !== held;
          }
          break;
        // (…a press in an editing host or the page's text, or a move of it that selects: the host focused where it is
        // not, and the text geometry made current for the engine to place the caret by (pointer.rs `place_caret`) — a
        // `selectionchange` that ProseMirror / Tiptap take a click by, a stale NodeSelection of an image clicked before
        // gone)
        case PRESS_CARET: {
          const held = realmHooks.selectionRange();
          if (step[2]) focusElement(target);
          forgetCaretMove();
          ensureLayout(LAY_OUT_SHOWN);
          return realmHooks.selectionRange() !== held;
        }
        case PRESS_COLLAPSE_OUTSIDE:
        case PRESS_COLLAPSE_SELECTED:
        case PRESS_COLLAPSE:
          if (kind !== PRESS_COLLAPSE && isSelected(target, step[2]) !== (kind === PRESS_COLLAPSE_SELECTED)) break;
          if (!selectionStarts(null, target, step[2])) return true;
          realmHooks.collapseSelection(target, step[2]);
          break;
        // (…a selection anchored in an editing host is not extended out of it, a press in another host places its caret:
        // no typing takes what was not selected there; one a listener moved out is the listener's)
        case PRESS_BEGIN_EXTEND: {
          const held = realmHooks.selectionRange();
          const host = hostHolding(target);
          const anew = held === null || anchoredOutOf(host, held);
          if (anew && held !== null && host === null) return true;
          if (anew || dom.rangeCollapsed(held)) {
            if (!selectionStarts(anew ? null : held, target, step[2])) return true;
          }
          if (anew) {
            realmHooks.collapseSelection(target, step[2]);
            break;
          }
          if (anchoredOutOf(host, realmHooks.selectionRange())) return true;
        }
        // falls through
        // (…nor into another tree, which would drop it)
        case PRESS_EXTEND: {
          const held = realmHooks.selectionRange();
          if (held === null) realmHooks.collapseSelection(target, step[2]);
          else if (dom.rangeComparePoint(held, nidOf(target), step[2]) !== null) realmHooks.extendSelection(target, step[2]);
          break;
        }
        // (…what the pointer did to a select's options, done: pointer.rs `option_step`)
        case PICKED:
          showPicked(target, step[2]);
          break;
        case NOTIFY_PICKED:
          notifySelectPicked(target);
          break;
        case PRESS_WORD:
          selectWordAt(target);
          break;
        // (…what the press selected in a text control's value, the engine's: pointer.rs `place_in_control`)
        case CONTROL_SELECTED:
          textSelectionChanged(target, step[2] !== 0);
          break;
        case SPIN:
          spinNumber(target, step[2]);
          break;
        case SLIDE:
          slideTo(target, step[2]);
          break;
        case COMMIT_SLIDE:
          fireChange(target);
          break;
        case COMMIT_SPIN:
          commitChangeKeepingFocus(target);
          break;
        // (…a press that may be on an editor's text, read as its drag would begin: pointer.rs `read_press_text`)
        case READ_TEXT:
          ensureLayout(LAY_OUT_SHOWN);
          break;
      }
    } catch (_) {}
    return false;
  }
  // Whether the point (`node`, `offset`) is in what is selected, its ends included.
  function isSelected(node, offset) {
    const selected = realmHooks.selectionRange();
    return selected !== null && !dom.rangeCollapsed(selected) && dom.rangeComparePoint(selected, nidOf(node), offset) === 0;
  }
  // The pointer's point at a viewport point, with the keys `mods` holds.
  function pointAt(x, y, mods) {
    return {
      __proto__: null, clientX: x, clientY: y, screenX: x, screenY: y,
      shiftKey: !!mods.shiftKey, ctrlKey: !!mods.ctrlKey, altKey: !!mods.altKey, metaKey: !!mods.metaKey
    };
  }
  // The hovered element alone (none for null), no pointer moved and no event fired: the state the `:hover` rules match,
  // which the cascade's and the layout's specs flip in the middle of a script.
  hostSteps.hoverElement = (el) => setHoveredElement(globalThis.document, el);
  // Ruby-callable hover: the pointer moved to the element's centre, scrolled into view first, as WebDriver's pointer move
  // does — over what is there inside it.
  hostSteps.setHover = function (h) {
    const n = pointedAt(lookup(h));
    if (!n) return;
    ensureInView(n);
    const r = pointerRectOf(n);
    const x = mathFloor(r.x + r.width / 2), y = mathFloor(r.y + r.height / 2);
    movePointer(pointerTargetOf(n, x, y), pointAt(x, y, { __proto__: null }));
  };
  // Take the planned submission (navigation_plan.rs) for the Ruby side: its request as it was submitted
  // (form-fields.js `formSerialize`), or null. Used by `Browser#consume_pending_form_submit` after each user action
  // that might have triggered `<select onchange="$('#f').submit()">`.
  hostSteps.takePendingFormSubmit = () => dom.takeSubmission();
  // …it while it is planned, where the page's `navigation` is to be told of it (navigation.js `keepSubmission`), or null; and,
  // told, whether it goes on: planned no more where it doesn't, and sending the Referer `referrer`, taken before it was told.
  hostSteps.untoldSubmission = () => {
    const request = dom.plannedSubmission();
    return request?.navigation ? request : null;
  };
  hostSteps.submissionTold = (id, goesOn, referrer) => {
    const request = dom.plannedSubmission();
    if (request?.navigation !== id) return;
    if (goesOn) {
      request.navigation = undefined;
      request.referrer = referrer;
    } else {
      dom.declineSubmission();
      hostSteps.navigationsTaken();
    }
  };
  // (…the navigation and the download planned as the host takes them, as the engine answers them from `at` on:
  // navigation_plan.rs `takeNavigation`, `takeDownload`)
  function plannedNavigation(p, at) {
    const nav = { url: p[at], referrer: p[at + 1], userActivated: p[at + 3], ongoing: p[at + 4], replace: p[at + 5], container: p[at + 6], prompted: p[at + 7] };
    if (p[at + 2]) nav.blob = p[at + 2];
    return nav;
  }
  const plannedDownload = (p, at) => ({ url: p[at], filename: p[at + 1], realm: p[at + 2], policy: p[at + 3], blob: p[at + 4] });
  function takePlannedNavigation() {
    const p = dom.takeNavigation();
    return p && plannedNavigation(p, 0);
  }
  hostSteps.takePendingNavigation = takePlannedNavigation;
  hostSteps.takenNavigationAsked = () => dom.takenAsked();
  hostSteps.navigationDeclined = () => dom.navigationDeclined();
  hostSteps.takePendingDownload = function () {
    const p = dom.takeDownload();
    return p && plannedDownload(p, 0);
  };

  // Replace the document with a freshly-parsed one — Capybara's `visit` ends up here. The parse runs each
  // parser-blocking script at its end tag (`onScript`), and "the end" (`theEnd`) the deferred rest.
  // (…the parse's grafting phase over however it ends: a parse that throws must not leave dynamic `<script>` insertion
  // suppressed for the rest of the page)
  hostSteps.loadDocument = function (html, contentType, refresh = null, link = null) {
    try { return loadDocument(html, contentType, refresh, link); } finally { __inHTMLGrafting = false; }
  };
  function loadDocument(html, contentType, refresh, link) {
    // (…and what only a secure context has, as this document's environment is one or not: a realm kept for it may have been
    // the other)
    exposeSecureContextConstructs();
    // (…and what a kept realm's `navigation` lists)
    realmHooks.navigationDocumentMade();
    // A document of its own starts loading, with an asset memo of its own on the host (`externalAsset`).
    setDocToken(typeof hostObject.assetDocumentStarted === 'function' ? hostObject.assetDocumentStarted() : null);
    // Each document lands here in a fresh realm — the snapshot's bridge and vendor bundle, no page script run yet, a
    // session reset's about:blank at most (v8_runtime.rb `reuse_untouched_realm`) —
    // whose `document` it fills: the page's, a frame's, an auxiliary window's (a `javascript:` URL frame's string
    // result loads into the frame's realm a second time, an initial about:blank's Window is kept for the document a
    // navigation to its origin makes): loading, its load lifecycle begun anew — `loading` for the whole parse, so a
    // custom element connected and a parser-blocking script run during it see it, not the last document's `complete`
    // (Forem's `base.js`: ahoy.js schedules `ahoy.start()` by `documentReady`, which would run before
    // `ahoy.configure` undid the test-env opt-out) — what the last document loaded into it had let go of, and what it
    // begins with taken: its referrer, its referrer policy, its Last-Modified time (the engine's, document_lifecycle.rs
    // `docLoadBegin`: its hovered element, its cascade's key, its fetched sheets and its fonts' downloads among them). (What the old page
    // planned goes with the realm's reset as the new page parses: navigation_plan.rs.)
    dom.docLoadBegin(nidOf(globalThis.document), subresourceHost);
    // The document's environment is a service-worker client from its creation, before any of its scripts runs — one
    // that posts to a worker while it loads is a client that worker's Clients find — reported as it was created
    // (`initializeDocument`), and here for one no navigation created (sw_registry.rs `swClientFacts`). A report that
    // fails loses only the report, not the load.
    try { reportAsClient(); } catch (_) {}

    // The document's encoding (the live document is reused across visits, so it is set on every load): a document
    // arriving as BYTES — a response, a data: or blob: URL — is decoded here, where its parent is at hand, as HTML's
    // encoding sniffing decides (natively, document_encoding.rs: a frame's document inherits its parent's). One
    // arriving as text is a string to begin with (`srcdoc`, about:blank, a javascript: URL's result): UTF-8.
    // (…and an image's, an audio's or a video's response the UTF-8 markup it is shown in: media_document.rs)
    let encoding = 'UTF-8';
    const __ct = contentTypeEssence(String(contentType || '')) ?? '';
    const kind = dom.documentKind(__ct);
    if (kind === DOCUMENT_MEDIA) {
      html = dom.mediaDocumentBegin(html, __ct);
    } else if (arrayBufferIsView(html)) {
      const decoded = dom.decodeDocument(html, String(contentType || ''), false);
      html = decoded[0];
      encoding = decoded[1];
    }
    setEncoding(globalThis.document, encoding);
    // …and the `Refresh` header its response has (`refresh`) the first to say one, before any `<meta>` it parses: HTML
    // "create and initialize a Document object"
    if (refresh != null) declarativeRefresh(refresh, false);

    __inHTMLGrafting = true;
    const source = String(html == null ? '' : html);
    const d = globalThis.document;
    // A document reports the response MIME as `document.contentType` — including
    // a frame loading a non-HTML resource (text/css, text/plain) and a direct
    // navigation to one (Discourse's `become.json` sign-in). Such a response is
    // still an HTML document (its text in a <pre>) and keeps HTML semantics:
    // `isHtmlDocument` is false of an XML MIME type alone.
    // Set it on EVERY load (the live `d` is reused across visits) so a prior
    // non-HTML contentType can't leak onto a later HTML page; `__ct` is '' when
    // unspecified → 'text/html'.
    setLoadedType(d, __ct || 'text/html');
    __streamPendingConnect = newList();
    // Parse the response directly into the live document, REUSING its
    // <html>/<head>/<body> identities: library IIFEs (jQuery 3.x) capture
    // `document.documentElement` at eval time, so replacing the skeleton would
    // strand them. The parse drops the prior tree, rebuilds the prolog, quirks flag
    // (`compatMode`), skeleton opening-tag attributes (Redmine's
    // `body.controller-X.action-Y` cascade scoping), and the full tree. The
    // streaming hooks (`__streamHooks`) interleave it with execution the way a
    // real browser does: each parser-blocking classic <script> runs inline at
    // its `</script>` against the partial, connected tree, and per-insertion
    // MutationObserver records fire once a parse-time observer exists.
    // (…an XML document's by the XML rules — case-sensitive names, namespaces, no implied skeleton, the tree replaced
    // whole — and otherwise the same, the sheets that block its scripts too)
    dom.parserBegins();
    // (…a new page: a fresh arena, which the new tree fills as it is parsed)
    invalidateArena();
    // What its `Link` header (`link`) has it obtain, begun before its parse: HTML "process link headers"
    if (link != null) linkLoadSteps(dom.processLinkHeaders(nidOf(d), link, subresourceHost));
    const ended = kind === DOCUMENT_XML ? parseXmlIntoLive(d, source, __streamHooks)
                                        : parseHtmlIntoLive(d, source, __streamHooks, kind === DOCUMENT_TEXT);
    if (kind === DOCUMENT_MEDIA) dom.mediaDocumentEnd();
    // Connect / upgrade the tail — everything appended after the last inline
    // script (or the whole tree when the page authored no parser-blocking
    // script). The streaming `onScript` already connected each earlier segment.
    drainStreamConnect();
    // Final cascade for the complete tree. Content-keyed, so it's a no-op when a
    // parse-time rebuild already covered the authored stylesheets; it backstops
    // pages whose styles arrived after the last (or with no) inline script.
    rebuildCascade();
    // Flip the dynamic-script gate on: post-load <script> appends
    // (Rails-UJS dataType:'script' eval into head, jQuery .html() of
    // a fragment containing <script>) will now run via the
    // fireCEConnect → maybeRunScript path.
    __inHTMLGrafting = false;
    // Run the deferred remainder — modules + external defer/async. (…none of a parse a `document.open()` replaced: the document written runs its own
    // "the end" as it is closed)
    if (ended) theEnd(d);
    return handleOf(globalThis.document);
  }

  // The per-visit setters, as one call rather than a Ruby↔V8 round trip each: safe because every
  // setter is idempotent and order-insensitive past `loadDocument`.
  hostSteps.bootContext = function (opts) {
    dom.setHostWindow(opts.mail, opts.popupBlocking, opts.touch, opts.autoplay);
    // (…the size the document is LOADED into, which is no resize of it: the resize steps take their first size from
    // there)
    if (typeof opts.viewportW === 'number' && typeof opts.viewportH === 'number') {
      dom.viewportSet(opts.viewportW, opts.viewportH, true);
      invalidateLayout();
    }
    hostSteps.setTraceActive(!!opts.traceActive);
    realmHooks.setTimezone(opts.timezone || '');
    // (…its time origin, now: the host's wall clock, or the last page's `Date` where that ran ahead of it — with the host's
    // clock's offset, `travel_to`'s)
    if (typeof opts.clockEpochMs === 'number') hostSteps.setClockEpoch(opts.clockEpochMs, 0, 0, opts.timeTravelOffsetMs);
    const init = opts.init;
    hostSteps.updateLocation(init.url);
    hostSteps.initializeDocument(init);
    return hostSteps.loadDocument(opts.html, init.contentType, init.refresh ?? null, init.link ?? null);
  };
  // The document about to load, made as the engine decided (document_init.rs `documentInit`, HTML "create and
  // initialize a Document object"), its URL set before (`bootContext`, v8_runtime.rb `load_document`): created in this
  // realm by the engine (document_init.rs `documentCreate`: its origins and sandboxing, its about base URL, its referrer,
  // its policy container, its agent, its Last-Modified time — `lastModified`, epoch ms: its response's) — and
  // its classic history API state (a replay's, its entry's) and the service worker that controls it, before any of its
  // scripts asks: its environment that worker's client in the registry (sw-client.js `reportAsClient`). What it begins
  // with taken as it loads (document_lifecycle.rs `docLoadBegin`); its type, its Refresh and its Link the load's (`loadDocument`).
  hostSteps.initializeDocument = function (init) {
    dom.documentCreate(nidOf(globalThis.document), init);
    if ('historyState' in init) hostSteps.setHistoryState(init.historyState);
    reportAsClient(init.controller ?? 0);
  };

  // A task "the end" queues for this realm's document — its DOMContentLoaded, its load — for the document it loads now
  // (`generation`, the engine's number of it: a reused realm's next document, an initial about:blank's Window kept for
  // the document of its origin a navigation makes, a document opened again, owes its own), which the engine says is due
  // as it runs (document_lifecycle.rs): a task of the page's event loop for a window `window.open` made in its isolate
  // (one event loop for an agent's windows: window.js `realmHooks.queueTaskOfTheEnd`) — ahead of the tasks due with it, the
  // DOMContentLoaded one, and the load one of a window's own event loop where nothing delays the load as it is queued
  // (timers.rs `AHEAD`: once each, so nothing starves).
  const END_CONTENT_LOADED = 0, END_LOAD = 1;
  function queueTaskOfTheEnd(step, generation) {
    if (dom.isSteppedWindow()) {
      hooksOf(realmGlobalOf(0)).queueTaskOfTheEnd(realmHooks.realmId(), step, generation, step === END_CONTENT_LOADED);
    } else {
      const ahead = step === END_CONTENT_LOADED || !dom.loadDelayedNow();
      queueTask(() => realmHooks.taskOfTheEnd(step, generation), 0, ahead);
    }
  }
  // HTML "the end" step 6, its DOMContentLoaded task — and then, steps 7-9, the task of its load, queued as that one
  // ends: after what its DOMContentLoaded handlers queued (a message one posts its opener is heard before the load, as
  // Firefox 159 has it — Chrome 156 fires the load first; HTML lets the event loop choose), after the timers and the
  // messages its parse queued. Once nothing delays it, its task — its readiness complete, its load, its `pageshow`
  // (`fireWindowLoad`); one its images or its frames delay set delayed by that task and fired as a task again once
  // nothing does (`realmHooks.loadBlockerSettled`). A written document's load (one `document.open()` made loading) owes its
  // container's load too, where it was not muted (`DUE_WRITTEN`).
  realmHooks.taskOfTheEnd = (step, generation) => {
    if (step === END_CONTENT_LOADED) {
      fireContentLoaded(generation);
      queueTaskOfTheEnd(END_LOAD, generation);
      return;
    }
    fireDueLoad(generation);
  };
  function fireDueLoad(generation) {
    const due = dom.docLoadDue(nidOf(globalThis.document), generation);
    if (due !== 0) fireLoadTask(due);
  }
  // …DOMContentLoaded at the document, where it is due.
  function fireContentLoaded(generation) {
    const doc = globalThis.document;
    if (!dom.docContentLoadedDue(nidOf(doc), generation)) return;
    try { fireEvent(doc, new Event('DOMContentLoaded', { __proto__: null, bubbles: true, cancelable: false })); } catch (_) {}
    // (…and, in the same task, its ServiceWorkerContainer's client message queue enabled: HTML "the end")
    enableClientMessageQueue();
    // (…its load after it, where a handler took out the last that held it)
    if (dom.docContentLoadedEnd(nidOf(doc))) fireDueLoad(generation);
  }
  // HTML "the end" for the document its parser ended (steps 3-6): its readiness `interactive`, the `async` scripts its waits landed, its deferred scripts — each waited on as it comes — those that fetch
  // nothing, and its DOMContentLoaded queued: the engine's steps (script_lists.rs `theEndNext`), each taken here.
  // (…fired there and then for a script-created parser's, HTML's task all the same: Chrome 159 and Firefox 162 both fire it
  // before the `document.close()` that ended the parser returns, though they part on when its load follows, a task here)
  // (…`onStack`: a script-created parser's, ended beneath a script — `document.close()`'s caller, or the writer of the
  // script that closed it. Where its deferred scripts are still to land, that caller is returned to and "the end" goes on
  // from a task as the first of them is due: `THE_END_SUSPEND`)
  function theEnd(doc, onStack = false) {
    runSheetWaitersParsed();
    theEndFrom(doc, dom.theEndBegin(nidOf(doc)), onStack);
  }
  function theEndFrom(doc, end, onStack) {
    let suspended = false;
    try {
      for (;;) {
        const next = dom.theEndNext(end, onStack), s = next[1];
        switch (next[0]) {
          case THE_END_ABORTED:
            finishAbortedParser(doc);
            return;
          case THE_END_READY:
            readinessChanged(doc);
            queueReleased(dom.sheetWaitersParserDone());
            break;
          case THE_END_RUN_LISTED:
            runListedScript(s, next[2] === 1);
            break;
          case THE_END_UNFETCHED:
            beginLanding(s, dom.unfetchedLandingBegin(nidOf(s)));
            break;
          case THE_END_DELIVER:
            if (hasObservers() && hasQueuedRecords()) deliverMutations();
            break;
          case THE_END_CONTENT_LOADED:
            if (onStack) realmHooks.taskOfTheEnd(END_CONTENT_LOADED, next[2]);
            else queueTaskOfTheEnd(END_CONTENT_LOADED, next[2]);
            return;
          case THE_END_SUSPEND:
            suspended = true;
            queueResponseTask(() => theEndFrom(doc, end, false), next[2]);
            return;
          default:
            return;
        }
      }
    } finally {
      if (!suspended) dom.theEndOver(end);
    }
  }
  // HTML "spin the event loop" as the parser waits on a fetch (script.rs `parser_waits`): the tasks queued by `mark` and due
  // run first, the fetch's response landing behind them — none under a script of the page's, whose run to completion holds
  // the event loop (one a `document.write` parses, a frame's its parent's script builds).
  function parserSpin(mark) {
    if (mark !== 0 && !scriptOnStack()) hostSteps.runQueued(mark, true);
  }
  // A script its end tag put on the parser's lists run, as "the end" comes to it, or its landing (HTML "execute the script
  // element"): a module, or an external `defer` or `async` one.
  // (…`awaited` for a deferred one, whose fetch "the end" waits on)
  function runListedScript(s, awaited = false) {
    const prepared = prepareParserScript(s, BY_PARSER_LIST, awaited);
    if (prepared === 0) return;
    try {
      if (waitOnFetch(prepared)) runPrepared(prepared);
    } finally {
      releasePrepared(prepared);
    }
  }
  // …in its halves: its preparation, which begins its fetch (a module's run whole), and its run (`runPrepared`) — once the
  // parser has waited on it (`waitOnFetch`), the script nesting level back at zero where it is a pending parsing-blocking
  // script (html-tree-builder.js `runPending`): the engine's record of it (script_lists.rs `scriptPrepare`), its
  // number, 0 where nothing is left to run. Its preparation the engine's (script.rs `prepare_script`): its type, a classic
  // one's `nomodule` (the other half of differential serving), an empty `src` (a failed load, its `error` on a task), its
  // having run, being connected — at its end tag (`BY_PARSER`), not out of the after-parse lists (`BY_PARSER_LIST`) — and
  // scripting being enabled; one it returned from before it was "already started" (nothing in it yet, a type that runs
  // nothing) left preparable by a later change.
  // (…a script whose type the connection steps its end tag ran made an import map registered; a module "the end" waits on,
  // as on a classic deferred one, its graph fetched as it runs, the tasks queued before the wait running first: HTML "the
  // end" step 3 spins for every entry of the list, Chrome and Firefox `inl t0 m.js`, csim-bench rv-sf-probe `v_mod_t0`)
  function prepareParserScript(s, by, awaited) {
    const prepared = dom.scriptPrepare(nidOf(s), by, awaited, subresourceHost);
    const what = prepared % 8, id = (prepared - what) / 8;
    switch (what) {
      case PREPARED_ERROR:
        realmHooks.setTimeout(() => dispatchScriptLoad(s, false), 0);
        return 0;
      case PREPARED_IMPORT_MAP:
        registerImportMap(s);
        return 0;
      case PREPARED_MODULE:
        try {
          if (!awaited || waitOnFetch(id)) runPrepared(id);
        } finally {
          releasePrepared(id);
        }
        return 0;
      case PREPARED_CLASSIC:
        return id;
      default:
        return 0;
    }
  }
  // …the parser waiting on it, as the engine says (script_lists.rs `scriptWaitNext`) — the event loop spun past the tasks
  // queued before it (`parserSpin`), then on for a parser-blocking one's server's time (Browser#server_slept_ms: what a
  // server's `sleep` runs the event loop for, a timer that runs in it free to open the document anew, as HTML's open steps
  // let one whose active parser runs no script — Chrome and Firefox, rv-r13-probe `s5_open`), or until a deferred one's
  // fetch has landed (`awaitLanding`) — whether it goes on to run it.
  function waitOnFetch(prepared) {
    for (;;) {
      const next = dom.scriptWaitNext(prepared, subresourceHost);
      if (next === undefined) return false;
      switch (next[0]) {
        case WAIT_SPIN:
          parserSpin(next[1]);
          break;
        case WAIT_SERVER:
          hostObject.serverSlept(next[1]);
          break;
        case WAIT_AWAIT:
          awaitLanding(next[1]);
          break;
        // (…and its style sheets that block it, their load tasks as late as their servers took: none under a script of the
        // page's, whose run to completion holds the event loop)
        case WAIT_SHEETS:
          awaitSheets();
          break;
        case WAIT_GO:
          return true;
        default:
          return false;
      }
    }
  }
  // …and let go of, however its wait and its run ended — a throw out of a spin, a parser aborted between them — its fetch
  // with it: the record's life is the parser's use of it (script_lists.rs `scriptRelease`; none left where its run took it).
  function releasePrepared(prepared) {
    dom.scriptRelease(prepared, subresourceHost);
  }
  // (…as late as they come in, a sheet's `@import`s, learnt as its own load task runs, the next round's)
  const sheetsLoaded = () => dom.sheetsBlockingLate() < 0;
  function awaitSheets() {
    if (scriptOnStack()) return;
    for (let i = 0, late; i < SPIN_ROUNDS && (late = dom.sheetsBlockingLate()) >= 0; i++) {
      if (hostSteps.spinUntil(sheetsLoaded, late) === SPIN_NAVIGATION) return;
    }
  }
  // …and run (script_lists.rs `scriptRun`): its source text, its `load` or `error` — HTML "execute the script element": at
  // once, before the parser goes on, Chrome and Firefox alike — or its module script.
  function runPrepared(prepared) {
    const ran = dom.scriptRun(prepared, subresourceHost);
    if (ran === null || ran === undefined) return;
    const s = ran[1];
    switch (ran[0]) {
      case RUN_PARSER_SCRIPT:
        executeParserScript(s, ran[2], ran[3]);
        return;
      case RUN_PARSER_EVENT:
        scriptEventDone(s, ran[2]);
        return;
      case RUN_PARSER_MODULE:
        runModuleScript(s, ran[2]);
        flushMutationDelivery();
        return;
      default:
    }
  }
  // HTML "spin the event loop" until the fetch `fetch` has landed (script_fetch.rs): every task due before its landing runs
  // first — one queued as it spins too, as a network's real time lets it in (Chrome and Firefox: a zero timer a zero timer
  // set runs before a deferred script, csim-bench r13 `v_dfr_two_t`), an `async` script's landing among them (both: `inl a.js
  // d.js dcl` for an async script after a deferred one whose server took time, r13 `p_dfrasy_50_0`) — the clock moving on
  // to it where its server took time. None under a script of the page's, whose run to completion holds the event loop.
  // (…a worker a task asked something run to now as the spin goes on; the navigation turn, which the host takes once the
  // parse's call is over, the spin's end: what it waits for lands then)
  const SPIN_ROUNDS = 64;
  function awaitLanding(fetch) {
    if (scriptOnStack()) return;
    const landed = () => dom.scriptFetchLanded(fetch, false);
    for (let i = 0; i < SPIN_ROUNDS && !landed(); i++) {
      const wait = dom.scriptFetchDue(fetch);
      if (wait < 0 || hostSteps.spinUntil(landed, wait) === SPIN_NAVIGATION) return;
    }
  }
  // …and its source text run, as the script `url` named (null for an inline one).
  function executeParserScript(s, body, url) {
    // (…its throw logged with where it was, where no listener cancelled its `error` event. KNOWN NARROW GAP: the
    // checkpoint drains to exhaustion, so a microtask queued by a parser-fired custom-element connectedCallback (run by
    // drainStreamConnect between the previous script and this one, where the MO-only checkpoint at the parser's script step
    // doesn't drain Promise jobs) runs with `currentScript` this script, whereas a real browser would have run it at
    // stack-empty with currentScript null. No WPT subtest / app flow exercises a CE callback reading currentScript from
    // a microtask; fixing it would need a second full checkpoint after drainStreamConnect.)
    setScriptFlag(s, SCRIPT_ALREADY_STARTED, true);
    setScriptFlag(s, SCRIPT_RUN, true);
    executeClassicScript(s, body, url, true, (e, filename) => realmHooks.reportException(e, (ev) => {
      const where = url ?? ('(inline) ' + listJoin(asciiTokens(stringSlice(body, 0, 120)), ' '));
      logUncaught(e, '[csim] script threw in', where, ':', thrownDetail(e, ev));
    }, { filename, lineno: 1, colno: 1 }));
    // (…`load` for one from an external file, whatever it threw: HTML "execute the script element")
    scriptEventDone(s, true);
  }
  // A parser-run script's `load` (`ok`) or `error`, fired — and then what its handlers queued: HTML "clean up after
  // running a callback", the stack empty, performs a microtask checkpoint before the parser goes on (Chrome: a promise
  // its onload resolved settles before the next script runs), and the MutationObserver records the dispatch produced
  // are delivered.
  function scriptEventDone(s, ok) {
    dispatchScriptLoad(s, ok);
    if (parserCallbackCleanUpDue()) parserCheckpoint();
  }
  // …the checkpoint due, the stack empty, only where no script runs beneath the parser: one a script's `document.write`
  // parsed — or a frame its parent's script built — leaves it to that script's own cleanup.
  function parserCallbackCleanUpDue() {
    return scriptDepth === 0 && !scriptOnStack();
  }
  function parserCheckpoint() {
    microtaskCheckpoint();
    flushMutationDelivery();
  }
  function microtaskCheckpoint() {
    try { const y = hostSteps.yield; if (y) y(); } catch (_) {}
  }
  // A module script run (HTML "execute the script element"), its graph `gid` (module_map.rs) every module of it in: its
  // `error` where the graph is null — a module that could not be fetched, a `src` that did not parse (0) — an inline one's as
  // an external one's; else its graph's error to rethrow reported, or its graph linked and evaluated by the host — a throw in
  // it, or its link's error, reported — and its `load`.
  function runModuleScript(s, gid) {
    const result = gid ? dom.moduleGraphResult(gid) : null;
    let ok = result !== null;
    if (ok && arrayIsArray(result[0])) {
      reportModuleError(result[0]);
    } else if (ok) {
      // (…its realm the entry realm while its graph runs: HTML "prepare to run script", as a classic one's)
      const entry = dom.enterRealm(realmHooks.realmId());
      let ran;
      try { ran = ignoringDestructiveWrites(nodeDocumentOf(s), () => hostObject.evalModuleGraph(result)); }
      catch (e) {
        try { logError('[csim] module', scriptSourceOf(s) ?? '(inline)', 'failed:', e && (e.stack || e.message)); } catch (_) {}
        ran = false;
      } finally {
        dom.exitRealm(entry);
      }
      if (arrayIsArray(ran)) reportModuleError(ran);
      else ok = ran === true;
    }
    if (!ok && !scriptFlag(s, SCRIPT_FROM_EXTERNAL_FILE)) fireEvent(s, new Event('error'));
    // A module script fires `load` (or `error`) on its element once the graph has
    // finished loading + evaluating, same as a classic external script; an inline
    // module (none from an external file) fires none (`dispatchScriptLoad`).
    dispatchScriptLoad(s, ok);
  }
  // An `import()` of `specifier` (rusty's dynamic-import hook, v8_runtime.rb), its import attributes' `type` (null: none),
  // made by code whose record carries the referring script `referring` (0: none — an event handler's, the client's): its
  // graph begun (module_map.rs `moduleImportBegin`), in parallel, each module landing as late as its
  // server took, the host told what it came to (`moduleGraphResult`'s answer, or its error to reject it with) as the
  // import's token `token` (`settleImport`) — at once where it failed as it began, on a networking task's turn once its
  // last module is in, or, where none of it waited on a fetch (the map has every module of it, or its failure), in a
  // microtask: HTML "fetch a single module script" completes at once on a map's entry, FinishLoadingImportedModule
  // then ContinueDynamicImport's reactions (WPT dynamic-import/microtasks: "should not drain the microtask queue when
  // loading an already loaded module"). (Chrome and Firefox wait for a task even then — `evaluated:1000 … t0` before it,
  // rr029p `t_loaded` — the spec wins.)
  hostSteps.moduleImport = (token, specifier, type, referring) => {
    // (…of a document no longer fully active — a removed frame's, its realm's script still called — none: a TypeError at once)
    if (!realmHooks.isWorker && !dom.documentFullyActive()) {
      hostObject.settleImport(token, [['TypeError', 'import() of a document that is not fully active', null, null, null]]);
      return;
    }
    const begun = dom.moduleImportBegin(specifier, type, referring, subresourceHost);
    const gid = typeof begun === 'number' ? begun : 0;
    const land = () => {
      const due = gid ? dom.moduleGraphDue(gid) : 0;
      if (due > 0) {
        queueResponseTask(land, due);
        return;
      }
      const result = gid ? dom.moduleGraphResult(gid) : begun;
      hostObject.settleImport(token, result);
    };
    // (…one that failed as it began — a specifier that resolves to none, a type no module type is — rejected at once:
    // HostLoadImportedModule's FinishLoadingImportedModule then, inside import(), Chrome and Firefox `bare bogus foo badurl
    // micro t0`)
    if (begun !== null && !gid) {
      hostObject.settleImport(token, begun);
      return;
    }
    // (…a graph that waits on a fetch never gone on here: what it waits on lands on its fetch's task, not inside import() —
    // nor one whose going on, as far as the clock has come, landed one: `moduleGraphDue` may, and the graph then waited)
    const inMap = gid !== 0 && !dom.moduleGraphFetched(gid) && dom.moduleGraphDue(gid) === 0 && !dom.moduleGraphFetched(gid);
    if (inMap) platformMicrotask(land);
    else queueResponseTask(land, 0);
  };
  // The error an `import()` is rejected with — a module graph's error to rethrow, a fetch that failed — or a module
  // script's graph reports (`reportModuleError`): of its kind, made of this realm's own constructors, taken as the bridge
  // loaded, which no page script can stand in for, with no stack of the driver's — made anew, but one a module script
  // keeps, `kept` its number (module_map.rs `Rethrow::once`: its parse error, a request of it that resolved to none),
  // made once: every graph it fails rethrows the one value.
  // (…`Error` the realm's own, as the bridge loaded: its stack limit set on it, not on whatever a page made the global)
  const IntrinsicError = Error;
  const MODULE_ERRORS = { SyntaxError, TypeError, ReferenceError, RangeError };
  const keptErrorsMade = new InternalMap();
  hostSteps.moduleError = (name, message, kept = null) => {
    if (kept !== null && keptErrorsMade.has(kept)) return keptErrorsMade.get(kept);
    const Kind = objectHasOwn(MODULE_ERRORS, name) ? MODULE_ERRORS[name] : IntrinsicError;
    const limit = IntrinsicError.stackTraceLimit;
    IntrinsicError.stackTraceLimit = 0;
    let e;
    try { e = new Kind(message); } finally { IntrinsicError.stackTraceLimit = limit; }
    if (kept !== null) keptErrorsMade.set(kept, e);
    return e;
  };
  // A CSS module script's default export (HTML "create a CSS module script"): a constructed sheet of its text, its URLs
  // resolved against the module's base URL `base` (cssom.js `constructedSheetOf`), its module a synthetic one of it
  // (runtime_shared.rb `module_record_of`).
  hostSteps.cssModuleSheet = (text, base) => constructedSheetOf(text, base);
  // A module service worker's script graph (HTML "fetch a module worker script graph"), from `url` (module_map.rs
  // `moduleGraphBegin`): what it comes to, as `moduleGraphResult` answers (WorkerRuntime#eval_module_graph).
  // (…a service worker's, its job waiting on its evaluation: the graph fetched whole as it waits, its clock moved on to
  // each landing in turn — its last module's, as late as its servers took: `workerClockMovedBy`)
  hostSteps.moduleWorkerGraph = (url) => {
    const gid = dom.moduleGraphBegin(String(url), subresourceHost);
    if (!gid) return null;
    for (let due, i = 0; i < 4096 && (due = dom.moduleGraphDue(gid)) > 0; i++) hostObject.workerClockMovedBy(due);
    return dom.moduleGraphResult(gid);
  };
  // A module graph's error to rethrow (the host's `[name, message, filename, lineno]`: a module that could not be parsed,
  // a specifier that resolves to none, a link that failed) reported at the window, as HTML "run a module script" reports
  // it (`moduleError`), at where V8 found it, the document at 0 for a specifier.
  function reportModuleError(error) {
    const filename = error[2], lineno = error[3];
    const e = hostSteps.moduleError(error[0], error[1], error[4] ?? null);
    const where = { filename: filename ?? realmURL(), lineno: lineno ?? 0, colno: 0 };
    realmHooks.reportException(e, (ev) => logUncaught(e, thrownDetail(e, ev)), where);
  }
  // The three ways Capybara has to run a script: each its text the body of a function, as WebDriver's "execute a function
  // body" has it — the arguments in `arguments`, a `return` leaving it — compiled once. `evaluate_script`'s is `return
  // <text>`, as Capybara's Selenium driver, Cuprite and the Playwright driver all make it: an expression, whose value the
  // script's is, a statement (`var a = 1; a + 1`) a SyntaxError. Args coming over the wire may include
  // `{__elementHandle: id}` sentinels (Capybara passing Node instances), rehydrated to live elements.
  const scriptBodies = new InternalMap();
  function runBody(code, args) {
    let body = scriptBodies.get(code);
    if (!body) {
      body = new Function(code);
      scriptBodies.set(code, body);
    }
    return reflectApply(body, null, args);
  }
  // `run` of a script of the test's: what it compiles — its wrapper, itself, the strings it evaluates — governed by no
  // Content Security Policy of the page's (csp.rs `asDriverScript`), until it is cleaned up after as HTML's scripts are: a
  // microtask checkpoint, with the steps that follow it — a transaction the script made is inactive once it returns.
  const asDriverScript = (run) => dom.asDriverScript(() => {
    const before = dom.enterRealm(realmHooks.realmId());
    try {
      return run();
    } finally {
      dom.exitRealm(before);
      hostSteps.yield();
    }
  });
  // What a script of the test's comes to, as WebDriver's "execute script" has it (Chrome and Firefox): its value once its
  // microtasks have run — a promise's, or any thenable's, what that is fulfilled with, a rejection thrown to Ruby as the
  // script's own throw is — `taken` as the answer: at once where it has settled by then, else `{__pendingScript: id}`,
  // asked after (`pollScript`) as Ruby steps the page. (…its `then` read once, and called from a microtask, as a promise
  // resolved with it calls it)
  // (…this realm the entry realm while it runs: navigables.rs `entryRealm`)
  function scriptAnswer(run, taken) {
    let value, pending = 0;
    asDriverScript(() => {
      value = run();
      const then = thenOf(value);
      if (then) pending = awaitScript((resolve, reject) => callThen(value, then, resolve, reject), taken);
    });
    return pending ? hostSteps.pollScript(pending) : taken(value);
  }
  function thenOf(value) {
    if (value === null || (typeof value !== 'object' && typeof value !== 'function')) return null;
    const then = value.then;
    return typeof then === 'function' ? then : null;
  }
  const callThen = (value, then, resolve, reject) => platformMicrotask(() => {
    try { reflectApply(then, value, [resolve, reject]); } catch (e) { reject(e); }
  });
  const pendingScripts = new InternalMap();
  let lastPendingScript = 0;
  // A script to ask after, over once the promise `settle` settles is — its value `taken` then, as it is then.
  function awaitScript(settle, taken) {
    const id = ++lastPendingScript, script = { settled: false, threw: false, answer: undefined };
    pendingScripts.set(id, script);
    const settled = (threw, answer) => { objectAssign(script, { settled: true, threw, answer }); };
    promiseThen(new IntrinsicPromise(settle), (value) => {
      let answer;
      try { answer = taken(value); } catch (e) { settled(true, e); return; }
      settled(false, answer);
    }, (reason) => settled(true, reason));
    return id;
  }
  // The answer of script `id`, or that it is pending still; none of this document's went with the document it ran in.
  hostSteps.pollScript = (id) => {
    const script = pendingScripts.get(id);
    if (!script) throw new IntrinsicError('the document was unloaded before the script settled');
    if (!script.settled) return { __pendingScript: id };
    pendingScripts.delete(id);
    if (script.threw) throw script.answer;
    return script.answer;
  };
  // …which Ruby gave up on; and every one of a document its window goes on from (dom-nodes.js `renewDocument`).
  hostSteps.dropScript = (id) => { pendingScripts.delete(id); };
  realmHooks.dropScripts = () => { pendingScripts.clear(); };
  hostSteps.evalScript = (code, args) => scriptAnswer(() => runBody('return ' + code, scriptArgs(args)), jsonClone);
  // Run the script, drop what it returns — a promise's outcome waited for all the same. Lets execute_script tolerate
  // scripts whose result is a chainable jQuery object or other
  // structure the marshaller would walk recursively
  // (StackOverflowError when prevObject self-references chain).
  hostSteps.execScript = (code, args) => scriptAnswer(() => runBody(code, scriptArgs(args)), () => undefined);
  // Capybara's `Session#evaluate_async_script` reaches here: its value what the script calls its callback — the last of its
  // arguments — with, a promise's its outcome. What it throws, and the rejection of a promise it returns, are thrown to
  // Ruby, where the callback was not called first.
  hostSteps.evalAsyncScript = (code, args) => {
    let pending;
    asDriverScript(() => {
      pending = awaitScript((resolve, reject) => {
        // (…the callback added by the intrinsic: no `Array.prototype` method a page replaced sees or changes one)
        const given = scriptArgs(args);
        const value = runBody(code, listBuild((add) => {
          for (let i = 0; i < given.length; i++) add(given[i]);
          add((v) => { resolve(v); });
        }));
        const then = thenOf(value);
        if (then) callThen(value, then, () => {}, reject);
      }, jsonClone);
    });
    return hostSteps.pollScript(pending);
  };
  const scriptArgs = (args) => rehydrateArgs(args || pageList());
  // (…walked by index and by the `Object.keys` the snapshot had: a page's own `map` or iterator is no step of the host's)
  function rehydrateArgs(args) {
    if (isArray(args)) return listMap(args, (v) => rehydrateArgs(v));
    if (args && typeof args === 'object') {
      if (typeof args.__elementHandle === 'number') return lookup(args.__elementHandle);
      const out = {};
      const keys = objectKeysOf(args);
      for (let i = 0; i < keys.length; i++) out[keys[i]] = rehydrateArgs(args[keys[i]]);
      return out;
    }
    return args;
  }
  // The items of a WebDriver "collection" (§13.2) — an array, an `arguments`, a NodeList, an HTMLCollection or
  // `document.all`, a FileList, a DOMTokenList; any realm's, the platform's read off its slots where a page's patching of
  // its prototype does not reach — or null for anything else.
  function collectionItems(v) {
    if (arrayIsArray(v) || reflectApply(objectToString, v, NO_ARGUMENTS) === '[object Arguments]') return v;
    const list = slotsOf(v, 'NodeList');
    if (list) return list.nodes();
    const collection = slotsOf(v, 'HTMLCollection') ?? slotsOf(v, 'HTMLAllCollection');
    return collection ? collection.live() : filesOf(v) ?? tokensOf(v) ?? null;
  }
  // A script's value as WebDriver has it (§13.2 "JSON clone"), which Capybara's Selenium driver hands back in Chrome and
  // Firefox (159 and 162 measured, 2026-12-28): what JSON has no number for (NaN, an infinity) null; an element or a
  // shadow root a handle, which the Ruby side wraps in a Node; a window a reference to it; an object with a `toJSON` method
  // of its own what that returns; a collection each of its items; and any other its enumerable properties, the inherited
  // ones too, a function, a Map or a RegExp mostly `{}`. A Symbol and a BigInt are `{}` in both browsers, where the text
  // says nothing of them. Where the two part the text decides: an inherited `toJSON` (a Date's, a URL's) is not called
  // (Chrome's), and a typed array's or a DOMRectList's keys are its indices (Firefox's). An object that holds itself has
  // no clone, nor has one nested past what the host is handed whole: Selenium's raises from 100 levels on, the Ruby
  // client's limit (the browsers' own drivers from 200). (…a document or another node of no element is a node here as in
  // Chrome, where the text and Firefox find the cycle in it: a jQuery object, whose `prevObject` holds the document, is
  // what many a script comes to.)
  const DEEPEST_ANSWER = 250;
  function jsonClone(value, seen = new InternalSet()) {
    if (value === null || value === undefined) return null;
    switch (typeof value) {
      case 'boolean':
      case 'string': return value;
      case 'number': return numberIsFinite(value) ? value + 0 : null;   // (…-0 as 0)
      case 'symbol':
      case 'bigint': return {};
    }
    if (nodeTypeOf(value) !== undefined) return nidOf(value) >= 0 ? { __elementHandle: handleOf(value) } : null;
    if (isGlobal(value)) return windowReference(value);
    if (seen.has(value)) throw new IntrinsicError('cyclic object value');
    if (seen.size === DEEPEST_ANSWER) throw new IntrinsicError(`the value is nested more than ${DEEPEST_ANSWER} levels deep`);
    seen.add(value);
    try {
      if (objectHasOwn(value, 'toJSON') && typeof value.toJSON === 'function') return jsonClone(value.toJSON(), seen);
      const items = collectionItems(value);
      if (items) return listFrom(items, (v) => jsonClone(v, seen));
      const out = {};
      for (const k in value) out[k] = jsonClone(value[k], seen);
      return out;
    } finally {
      seen.delete(value);
    }
  }
  // …of a window, for the Ruby side to name (Driver#unwrap): a top-level one by its key, which outlives the documents it
  // goes on to, the isolate's own page's 0; a frame's by its realm. None of a frame that is gone.
  const WINDOW_REFERENCE = 'window-fcc6-11e5-b4f8-330a88ab9d7f', FRAME_REFERENCE = 'frame-075b-4da1-b6ba-e579c2d3230a';
  function windowReference(proxy) {
    const global = rawWindowOf(proxy), hooks = hooksOf(global);
    if (!hooks) throw new IntrinsicError('stale window reference: the frame is gone');
    const realm = hooks.realmId();
    return hooks.parent === global ? { [WINDOW_REFERENCE]: mathMax(dom.windowKeyOf(realm), 0) } : { [FRAME_REFERENCE]: realm };
  }
  // Capybara's own `visible?`, as a WebDriver answers it (layout.js `isDisplayed`).
  hostSteps.visible = function (h) {
    const n = lookup(h);
    return !!n && nodeTypeOf(n) === NODE_ELEMENT && isDisplayed(n);
  };

  // `obscured?` — the click-point occlusion test (hit_test.rs `obscured`, over the one box layout the
  // page's geometry reads too): an element is obscured when it's not visible, out of the viewport, or a
  // click at its centre lands on a non-descendant element on top.
  hostSteps.obscured = function (h) {
    const n = lookup(h);
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return true;
    return isObscured(n);
  };

  // What a frame's container gives the document it holds, seeded before that document loads — the body's first style is
  // too early for anything set afterwards: the `marginwidth` / `marginheight` the body takes its margins from. Ruby
  // re-navigates a frame with the seed `frameSeed` gives it, which builds the new realm the same way.
  function frameSeed(frameEl) {
    return { margins: [getAttribute(frameEl, 'marginwidth'), getAttribute(frameEl, 'marginheight')] };
  }
  // (…and the container itself, by its nid, which the new realm is linked to as it is made: the element the host holds,
  // whatever realm its navigable had last — and the origins and the sandboxing of the document it navigates to at `url`,
  // as its `sandbox` attribute was when the navigation began, with its `referrerpolicy` — the snapshot its start took, the
  // host's as it took its navigation (frame_navigation.rs `TargetSnapshot`): realm_location.rs `frame_origins`)
  hostSteps.frameSeed = function (h, url) {
    const el = lookup(h);
    if (!el) return null;
    const parts = dom.frameOrigins(nidOf(el), String(url ?? ''));
    return objectAssign(frameSeed(el), { container: nidOf(el), init: { origin: parts[0], location_origin: parts[1], frame_sandbox: parts[2], frame_policy: parts[3] } });
  };

  // Cross-realm geometry seam: a frame document lays out in its OWN realm, so it asks its parent realm for its container
  // `<iframe>`'s content box, its viewport (layout.js `takeFrameViewport`). Called only from a child realm's layout.js
  // (never from Ruby).
  realmHooks.frameContentBox = frameContentBox;

  // Move the window viewport (Capybara's `resize_to`) — the engine's one (viewport.rs), so `innerWidth`, the `@media`
  // cascade and the layout engine can't disagree. Called from Ruby only, which then runs the resize steps
  // (`resizeSteps`).
  hostSteps.setViewport = function (w, h) {
    dom.viewportSet(w, h);
    invalidateLayout();
  };
  // …and where it is: `[width, height]`.
  hostSteps.viewportSize = () => [viewportWidth(), viewportHeight()];

  // …and a frame's, taken as the realm is built: the size its document loads at, what a `resize` is measured from.
  hostSteps.takeFrameViewport = realmHooks.takeFrameViewport;

  // A frame's body takes its margins from its container's `marginwidth` / `marginheight` where it declares none (HTML
  // §15.3.2), pushed in by the parent realm as they stand — at the realm's build and on every write of either.
  hostSteps.frameMarginsChanged = function (width, height) {
    const body = globalThis.document && bodyOf(globalThis.document);
    dom.setContainerMargins(body ? nidOf(body) : -1, width, height);
  };

  // HTML's "run the resize steps": a window whose viewport is not the size it was at the last ones — a frame's, the
  // content box its container has now — fires `resize`, and then its frames run theirs (Chrome: the top window first).
  // Run at each rendering update, and by `resize_to` at once — an idle page runs no rendering update to run them in.
  // (…whether the window is not the size it was at the last ones the engine's: viewport.rs `resize_steps`; its visual
  // viewport, the layout viewport unscaled, then changed size too — CSSOM View: `resize` at its VisualViewport after)
  hostSteps.resizeSteps = function () {
    realmHooks.takeFrameViewport();
    if (dom.resizeSteps()) {
      fireEvent(globalThis, new Event('resize'));
      fireEvent(visualViewport, new Event('resize'));
    }
    if (dom.childFrames[0] === 0) return;
    for (let i = 0, list = dom.childRealms(); i < list.length; i++) {
      try {
        const win = hostNamespace.contextGlobal(list[i]);
        if (win && hooksOf(win).frameContainer) stepsOf(win).resizeSteps();
      } catch (e) {}
    }
  };

  // …and, after them, "evaluate media queries and report changes" for the window and then its frames, as `resize_to`
  // runs it at once too (the rendering update runs it for each document itself: timers.rs `RENDER_MEDIA`).
  hostSteps.mediaQuerySteps = function () {
    realmHooks.reportMediaChanges();
    if (dom.childFrames[0] === 0) return;
    for (let i = 0, list = dom.childRealms(); i < list.length; i++) {
      try {
        const win = hostNamespace.contextGlobal(list[i]);
        if (win && hooksOf(win).frameContainer) stepsOf(win).mediaQuerySteps();
      } catch (e) {}
    }
  };

  // `Node#rect` — the element's border-box (viewport-relative), backing the spatial selectors
  // and coordinate drag. Same additive layout seam as obscured; the app-facing
  // getBoundingClientRect is unchanged.
  hostSteps.rect = function (h) {
    const n = lookup(h);
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return { x: 0, y: 0, width: 0, height: 0 };
    return rectOf(n);
  };

  // …and the box a synthetic POINTER is aimed at, which is not the same one: WebDriver measures
  // its in-view centre point on the element's FIRST client rect (they differ only for an inline
  // that wrapped — whose bounding box's centre is the paragraph between its two lines), and it
  // measures it AFTER scrolling the element into view. Reading it before, as the driver's Ruby
  // side does, meant clipping a rect that was still off-screen down to nothing and aiming the
  // pointer at the corner of the viewport; `clickResolve` scrolls again and finds the
  // element where this left it, so the two agree.
  hostSteps.pointerRect = function (h) {
    const n = pointedAt(lookup(h));
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return { x: 0, y: 0, width: 0, height: 0 };
    ensureInView(n);
    return pointerRectOf(n);
  };

  // Capybara `scroll_to(:current, offset: [dx, dy])` — a relative scroll from the current offset.
  hostSteps.scrollBy = function (selfH, dx, dy) {
    const self = lookup(selfH);
    if (!self || nodeTypeOf(self) !== NODE_ELEMENT) return;
    driverScrollBy(self, dx, dy);
  };

  // Capybara `scroll_to` (real): `selfH` is the element scroll_to was called on (the document root
  // for a session-level scroll, else an element); `targetH` a target element to bring into view, or
  // null with `pos`/`x`/`y` for a keyword / coordinate scroll. Drives the scroll offset so a
  // following obscured?/rect reflects it.
  hostSteps.scrollTo = function (selfH, targetH, pos, x, y) {
    const self = lookup(selfH);
    if (!self || nodeTypeOf(self) !== NODE_ELEMENT) return;
    const target = (targetH != null) ? lookup(targetH) : null;
    // (…Capybara's `scroll_to(element, align:)` is `element.scrollIntoView(...)` in the real drivers this one stands in for
    // — align :top the legacy `true`, :bottom `false`, :center `{block: 'center'}` — and `self` plays no part then)
    if (target && nodeTypeOf(target) === NODE_ELEMENT) {
      scrollIntoView(target, pos === 'bottom' ? 'end' : pos === 'center' ? 'center' : 'start', 'nearest');
    } else {
      driverScrollTo(self, pos, x, y);
    }
  };

  // A node's visible text (cascade.js `styleEngineVisibleText`, rendered.rs `visible_text`): the rendered text
  // collection — none for a node not rendered or skipped, a textarea's value — which Capybara's `has_text?` reads.
  // HTML's `innerText` getter (its textContent where it is not being rendered — `display: none`, `hidden`, an unrendered
  // ancestor, not `visibility: hidden` — else its rendered text), and the visible text a driver reads (`visible_text`):
  // the engine's, which keeps each node's for as long as nothing it reads can have moved (rendered.rs `Answered`) —
  // Capybara's `has_text?` polls the same unchanged node over and over.
  realmHooks.innerText = (node) => (node ? styleEngineInnerText(node) : '');
  hostSteps.visibleText = (h) => {
    const n = lookup(h);
    return n ? styleEngineVisibleText(n) : '';
  };
  // …the same of a node still alive, null of one that is not: Capybara's stale check and the read in one call (node.rb
  // `read_alive`)
  hostSteps.visibleTextIfAlive = (h) => (hostSteps.alive(h) ? hostSteps.visibleText(h) : null);

  // What a driver-initiated drop (`Element#drop`) drags: its strings, and its files the user's from disk. `types`
  // derives from the items, so adding an item is all it takes for the page to see the format.
  // (…a string's format its own, the last given of one replacing the first, as setData does)
  function makeDataTransfer(items) {
    const dt = new DataTransfer();
    for (let i = 0, list = items || pageList(); i < list.length; i++) {
      const it = list[i];
      if (it.kind === 'file') dt.items.add(pickedFile(it.file));
      else dt.setData(it.type, it.value);
    }
    return dt;
  }

  // Capybara `Element#drop(items)`: a drag from outside the page brought over the element and released there — HTML's
  // drag-and-drop processing model with no source node, as the pointer runs it (pointer.rs, drag_and_drop.rs).
  hostSteps.dropOnto = function (h, items) {
    const n = lookup(h);
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return false;
    dragFromOutside(makeDataTransfer(items));
    ensureInView(n);
    const point = pointerPoint(n, { __proto__: null });
    playPointer(POINTER_MOVE | POINTER_RELEASE, pointerTargetOf(n, point.clientX, point.clientY), point);
    return true;
  };
  // Capybara `Element#drag_to(other)`, the pointer's own gesture in the four parts the driver plays, the page settled
  // between them as it is between a user's (a real drag spans frames, and libraries schedule work in the gaps): the
  // press at the source's centre (`dragPress`); a first small move, which is what begins a drag — `dragstart` where what
  // was pressed can be dragged and the press's default action was not prevented, else the page's own (`dragNudge`); the
  // pointer brought over the target, at the point it enters its box and then at its centre — two points, so that what
  // reads a direction, or waits for a threshold of movement, sees it move (`dragOver`); and the release (`dragRelease`).
  // Whether it is HTML's drag and drop or the page's pointer events is the engine's to tell, at the first move
  // (pointer.rs `drag_source`) — `html5` says where the caller knows better. The keys of `mods` (Capybara's
  // `drop_modifiers:`) are held from the approach on. Each answers the point the pointer is left at.
  hostSteps.dragPress = function (h, html5) {
    const n = pointedAt(lookup(h));
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return null;
    ensureInView(n);
    const point = pointerPoint(n, { __proto__: null });
    const mode = html5 === true ? POINTER_FORCE_DRAG : html5 === false ? POINTER_NO_DRAG : 0;
    dragged = staysAt(movePointer(pointerTargetOf(n, point.clientX, point.clientY), point));
    if (dragged === null) return null;
    dragged.hooks.playPointer(POINTER_PRESS | mode, dragged.n, dragged.point);
    return [point.clientX, point.clientY];
  };
  // (…where the drag's last move came to: `movePointer`)
  let dragged = null;
  const DRAG_NUDGE = 5;
  hostSteps.dragNudge = function (h, x, y) {
    const n = pointedAt(lookup(h));
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return null;
    const r = pointerRectOf(n);
    // (…past the distance a drag begins at — pointer.rs `DRAG_THRESHOLD` — towards the edge it has room on, so the
    // pointer is over the source still where the source is wide enough)
    const nx = x + DRAG_NUDGE < r.x + r.width ? x + DRAG_NUDGE : x - DRAG_NUDGE;
    dragged = movePointer(pointerTargetOf(n, nx, y), pointAt(nx, y, { __proto__: null }), POINTER_BEGIN_ONLY);
    return [nx, y, dragged !== null && (dragged.answer & POINTER_DRAGGING) !== 0];
  };
  hostSteps.dragOver = function (h, x, y, dragging, held) {
    const n = pointedAt(lookup(h));
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return null;
    // (…the host's object read by its own members alone: a page's Object.prototype is none of them)
    const mods = { __proto__: null, ...held };
    // (…a drag's first iteration is where it began, over its source still: Chrome's and Firefox's first `dragenter`)
    if (dragging && dragged !== null) dragged.hooks.playPointer(POINTER_MOVE, null, pointAt(dragged.point.clientX, dragged.point.clientY, mods));
    ensureInView(n);
    const r = pointerRectOf(n);
    const at = dom.dragEntryPoint(x, y, r.x, r.y, r.width, r.height);
    movePointer(pointerTargetOf(n, at[0], at[1]), pointAt(at[0], at[1], mods));
    movePointer(pointerTargetOf(n, at[2], at[3]), pointAt(at[2], at[3], mods));
    return [at[2], at[3]];
  };
  // The press a command held given up, the command having failed: a drag it was making canceled, no button held.
  hostSteps.dragAbandon = function () {
    playPointer(POINTER_ABANDON, null, pointAt(0, 0, { __proto__: null }));
  };
  hostSteps.dragRelease = function (h, x, y, held) {
    const n = pointedAt(lookup(h));
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return false;
    const at = pointerIn(pointerTargetOf(n, x, y), pointAt(x, y, { __proto__: null, ...held }));
    dragged = null;
    at.hooks.playPointer(POINTER_RELEASE, at.n, at.point);
    return true;
  };

  // An element's handle, for an in-VM caller that holds the element itself (the WPT `test_driver` shim) to hand the
  // handle-keyed entry points (sendKeys, clickResolve) without a Ruby round-trip.
  hostSteps.registerNode = function (node) {
    return node && nodeTypeOf(node) === NODE_ELEMENT ? handleOf(node) : 0;
  };

  // The WebDriver obscured-click probe for a REAL top-level pointer click aimed
  // at `n`: hit-test the click point (the caller's client coordinates when it
  // supplied them, else the in-view centre) and answer the retryable
  // `{kind:'intercepted'}` action when an unrelated page-covering overlay would
  // receive it. Only genuine pointer clicks opt in — keyboard activation, label
  // forwarding and other synthetic re-entries through `clickResolve` are
  // default actions a browser performs regardless of overlays. KNOWN LIMIT: the
  // probe is realm-local, so a PARENT document's overlay over an iframe is not
  // seen here (obscuredAtPoint's cross-frame recursion is the model to adopt if
  // an app depends on it).
  // An ELEMENT click (`elementClick`) is refused too where the element has no size in view or is clipped away from its
  // point (hit_test.rs `clickRefusal`), where an action chain's press (a right click, a double click) is at whatever is
  // there: ChromeDriver's and geckodriver's alike.
  function clickInterceptionAt(n, mods, elementClick) {
    const rect = pointerRectOf(n);
    const px = typeof mods.clientX === 'number' ? mods.clientX : mathFloor(rect.x + rect.width / 2);
    const py = typeof mods.clientY === 'number' ? mods.clientY : mathFloor(rect.y + rect.height / 2);
    const sized = rect.width > 0 && rect.height > 0;
    const why = elementClick ? dom.clickRefusal(nidOf(n), px, py, sized, rect.clipped) : undefined;
    if (why !== undefined) return { kind: 'not_interactable', target: describeTarget(n), why };
    if (!sized) return null;
    // (…what receives it instead — an inert target's covering hit, an unrelated page-covering overlay — the engine's,
    // over the layout its rect was read from: hit_test.rs `clickObstructor`)
    const other = dom.clickObstructor(nidOf(n), px, py, typedArrayOf(Float64Array, [rect.x, rect.y, rect.width, rect.height]));
    if (!other) return null;
    return { kind: 'intercepted', target: describeTarget(n), other: describeTarget(other), x: mathRound(px), y: mathRound(py) };
  }
  function describeTarget(el) {
    const attrs = attrsOf(el);
    return '<' + tagOf(el) +
      (attrs && attrs.id ? ' id="' + attrs.id + '"' : '') +
      (attrs && attrs.class ? ' class="' + stringSlice(String(attrs.class), 0, 80) + '"' : '') + '>';
  }

  // The element the driver's pointer goes to for `n`: a drop-down's option has no box, and stands for its select
  // (list_box.rs `option_click_target`).
  const pointedAt = (n) => (n && isHtml(n, 'option') && dom.optionClickTarget(n)) || n;

  // The same probe for the click chains that don't route through
  // `clickResolve` (right click, double click) — Ruby asks first and
  // raises the retryable error before dispatching anything.
  hostSteps.clickInterceptedAt = function (h, mods) {
    const clicked = lookup(h), n = pointedAt(clicked);
    // (…a drop-down's option no more than its click asks: `clickResolve`)
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT || n !== clicked) return null;
    ensureInView(n);
    return clickInterceptionAt(n, { __proto__: null, ...mods });
  };

  // Why `set` and `send_keys` are refused of the element behind handle `h` before anything is played (interactable.rs),
  // as a click's refusal is told (`clickInterceptionAt`), or null where they are not. (…what `set` clicks, by its
  // click)
  const notInteractable = (n, why) => (why === undefined ? null : { kind: 'not_interactable', target: describeTarget(n), why });
  hostSteps.keysRefusal = function (h) {
    const n = lookup(h);
    return n && nodeTypeOf(n) === NODE_ELEMENT ? notInteractable(n, dom.keysRefusal(nidOf(n))) : null;
  };
  hostSteps.setRefusal = function (h, value, dated) {
    const n = lookup(h);
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return null;
    const why = dom.setRefusal(nidOf(n), value, dated);
    if (why !== true) return notInteractable(n, why);
    ensureInView(n);
    return clickInterceptionAt(n, { __proto__: null }, true);
  };

  // …and the testdriver shim's pointer actions, a WebDriver mouse's: a move (`phase` POINTER_MOVE), a press or a release
  // of `button`, the `detail`th click of it, at `target` — what is at the pointer, the document's element where that is
  // none — at the viewport point with the keys `mods` holds, every event of it the engine's to sequence. Its intents left
  // pending for the drain, as a page's own.
  hostSteps.pointerAction = (phase, target, x, y, button, mods, detail) => {
    const n = target && nodeTypeOf(target) === NODE_ELEMENT ? target : documentElementOf(globalThis.document);
    if (!n) return;
    dom.pointerFinds(nidOf(pointedIn(x, y)));
    playPointer(phase, n, pointAt(x, y, { __proto__: null, ...mods }), button, detail);
  };
  // …as a task, then `done`, as a user's is one: with no script beneath it, a listener's microtasks run before the next listener.
  hostSteps.pointerTask = (done, ...action) => {
    queueTask(() => {
      reflectApply(hostSteps.pointerAction, undefined, action);
      done();
    });
  };
  // …and its wheel's: turned by (dx, dy) at a viewport point, the pointer's or not. An event of each of `types` — `wheel`, and
  // what else a test's browser fires — is fired at what is there, in the document that has it (`pointerAt`), and what is not
  // canceled scrolls (scroll_into_view.rs `wheel_scroll_op`), a frame with no way to go the document around it. A wheel that
  // `goesOn`, turned again at the point in one action chain, is the gesture it was: its events go to what the first was at,
  // whatever its own scrolling has brought under the pointer since (Pointer Events 4's wheel event transaction; Chrome 159 and
  // Firefox 162 begin one with each chain).
  let turned = null;
  hostSteps.wheelAction = (x, y, dx, dy, mods, types, goesOn) => {
    if (!goesOn || turned === null || !turned.hooks.fullyActive() || !isConnected(turned.n)) turned = realmHooks.pointerAt(x, y, mods);
    turned.hooks.turnWheel(turned.n, turned.point, dx, dy, types);
  };
  realmHooks.turnWheel = (n, point, deltaX, deltaY, types) => {
    let canceled = false;
    for (let i = 0; i < types.length; i++) {
      const ev = new WheelEvent(types[i], { __proto__: null, ...point, bubbles: true, cancelable: hostSteps.heardCancelably(n, types[i]), deltaX, deltaY });
      try { dispatchEventForUserAction(n, ev); } catch (_) {}
      canceled ||= eventState(ev).canceled;
    }
    if (!canceled && isConnected(n)) realmHooks.scrollByWheel(n, deltaX, deltaY, point.clientX, point.clientY);
  };
  realmHooks.scrollByWheel = (n, dx, dy, x, y) => {
    if (!dom.wheelScroll(nidOf(n), dx, dy, x, y)) hooksOf(parentWindow())?.scrollByWheel(realmHooks.frameContainer, dx, dy);
  };
  // What the driver's pointer at the point Ruby gives hits — where WebDriver's element click lands, the event's real
  // target — when that is inside `n`: a closed details' summary, which a click on the details opens; a button's icon;
  // or whatever it is, where `n` has no size or is clipped away there.
  // `n` itself otherwise: no point, nothing laid out there, or an obstruction the caller has refused already.
  function pointerTarget(n, mods) {
    if (typeof mods.clientX !== 'number' || typeof mods.clientY !== 'number') return n;
    return pointerTargetOf(n, mods.clientX, mods.clientY);
  }
  // …and to the testdriver shim, whose actions aim at an element's point as the driver's own do: what is there inside it
  // (in its shadow tree too, unretargeted — the event retargets as it climbs), the element itself where what is there
  // is not inside it; at a viewport point, what is there.
  hostSteps.pointerTargetAt = (n, x, y) => (n ? pointerTargetOf(n, x, y) : hitTest(x, y));
  // …which offsets from an element are from: its in-view centre point where it is scrolled to (WebDriver's, floored;
  // `pointerRectOf`, the same box Ruby's centre is taken on).
  const pointerCentre = hostSteps.pointerCentre = (n) => {
    const r = pointerRectOf(n);
    return { x: mathFloor(r.x + r.width / 2), y: mathFloor(r.y + r.height / 2) };
  };
  // Where the driver's pointer acts on `n`, with the keys `mods` holds: the point Ruby gives (the element's centre, or
  // Capybara's offset), else — a click the testdriver shim asks for — the element's in-view centre point
  // (`pointerCentre`): where an image button's click selects its coordinate, and what ProseMirror's `isNear(event,
  // lastClick)` tells two clicks on different elements apart by.
  function pointerPoint(n, mods) {
    if (typeof mods.clientX === 'number' && typeof mods.clientY === 'number') return pointAt(mods.clientX, mods.clientY, mods);
    const centre = pointerCentre(n);
    return pointAt(centre.x, centre.y, mods);
  }
  // Capybara `right_click`: the secondary button pressed over the element (`contextPress`) and released
  // (`contextRelease`) — the press opening the context menu, `contextmenu`, as on Linux, where the menu opens on the press;
  // the release an `auxclick` (pointer.rs `MousePointer`).
  hostSteps.contextPress = function (h, mods) {
    let n = pointedAt(lookup(h));
    abandonPress();
    if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return null;
    ensureInView(n);
    mods = { __proto__: null, ...mods };
    n = pointerTarget(n, mods);
    const point = pointerPoint(n, mods), moved = movePointer(n, point), refusal = lostToMove(n, point);
    if (refusal !== null) return refusal;
    const at = staysAt(moved);
    if (at === null) return null;
    at.hooks.playPointer(POINTER_PRESS, at.n, at.point, 2);
    // (…the menu opened on what is there now, where a listener of the press took that document away)
    if (!at.hooks.fullyActive()) {
      const left = releasedAt(at, point);
      left?.hooks.playPointer(POINTER_MENU, left.n, left.point, 2);
    }
    pendingRelease = () => {
      const up = releasedAt(at, point);
      up?.hooks.playPointer(POINTER_RELEASE, up.n, up.point, 2);
    };
    return null;
  };
  hostSteps.contextRelease = function () {
    hostSteps.clickFinish();
  };
  // Where a pointer that came `at` a place (`movePointer`) is for its next event, unmoved: there still, but where a listener
  // took the element away, hid, moved or covered it, on what is there now, its boundary events told first (Chrome 159 and
  // Firefox 162, 2026-12-28) — or null, a listener of those having taken the document away.
  // (…or where the page changed what is there since, and the pointer was told as it was rendered: `there`, what was)
  const staysAt = (at) => at && at.hooks.pointerStays(at);
  realmHooks.pointerStays = (at) => {
    const point = at.point, there = pointedIn(point.clientX, point.clientY);
    if (there === null) return null;
    const found = dom.pointerFinds(nidOf(there));
    return found || there !== at.there || !isConnected(at.n) ? comeTo(there, there, point, POINTER_STILL, found) : at;
  };
  // …and where the release of a press made `at` a place, the pointer at `point` of this viewport still, is: what is there now
  // too where a listener of the press took that document away (Chrome 159, Firefox 162).
  function releasedAt(at, point) {
    return at.hooks.fullyActive() ? staysAt(at) : pointerIn(pointedIn(point.clientX, point.clientY), point);
  }
  realmHooks.fullyActive = () => dom.documentFullyActive();
  // The release of the press held (`mouseDownOnly`), `clickFinish`'s to make — and it let go of with none, a press left
  // unreleased being no press of the next gesture's.
  let pendingRelease = null;
  function abandonPress() {
    if (pendingRelease !== null) hostSteps.dragAbandon();
    pendingRelease = null;
  }
  // A click's release, of the press `pressAt` made — whose activation is the dispatch's, as any click's (dom-nodes
  // `activationBehavior`) — and what kind of thing it left planned, for Ruby to take as the plan has it (navigation_plan.rs
  // `clickPlanned`): a submission (a click handler's `form.submit()`, Rails-UJS's data-method form), or a link followed.
  // (leavePending: a testdriver click leaves them for the drain.)
  function releaseClick(at, point, detail, leavePending) {
    const up = releasedAt(at, point);
    up?.hooks.playPointer(POINTER_RELEASE, up.n, up.point, 0, detail);
    if (leavePending) return null;
    const planned = dom.clickPlanned();
    return planned === null ? null : { kind: planned === CLICK_SUBMIT ? 'submit' : 'follow' };
  }
  // Finish a click that was started with `mouseDownOnly: true`: its release, at what the press was at
  // (`releaseClick`), with the action shape `clickResolve` produces so Ruby can drive the navigate / submit
  // follow-up.
  hostSteps.clickFinish = function () {
    const release = pendingRelease;
    pendingRelease = null;
    return release ? release() : null;
  };
  // Click resolver: maps an element click to the outcome the Ruby side drives:
  //   - {kind:'submit'}           — it planned a form's submission
  //   - {kind:'follow'}           — …a link's navigation, or its download
  //   - {kind:'partial'}          — `mouseDownOnly`: pressed, its release `clickFinish`'s
  //   - {kind:'stale'}            — an action chain's, its element's frame gone as the pointer came to it (`lostToMove`)
  //   - {kind:'intercepted', …}   — another element would receive it, or {kind:'not_interactable', …} — it has no
  //     size in view, or is clipped away there (`clickInterceptionAt`)
  //   - null                      — everything else; checkbox/radio toggling happens inline so
  //     Ruby sees the new state on the follow-up read.
  hostSteps.clickResolve = function (h, modifiers, opts) {
    abandonPress();
    const clicked = lookup(h);
    if (!clicked || nodeTypeOf(clicked) !== NODE_ELEMENT) return null;
    let n = pointedAt(clicked);
    // WebDriver's element-click algorithm scrolls the target into view first, so a real browser
    // never clicks something that is off-screen. Page code reads that: floating-ui's `hide`
    // middleware — which positions every select-kit dropdown in Discourse — marks its reference
    // "hidden" and the menu never appears if the trigger is below the fold when it is clicked.
    ensureInView(n);
    // …and, for a REAL pointer click (Ruby's Browser#click opts in; synthetic
    // and forwarded activations don't), it hit-tests the click point before
    // dispatching: an unrelated element painted on top (a modal backdrop still
    // finishing its exit animation, a full-page overlay) RECEIVES the click in a
    // browser, so the driver refuses with the retryable "click intercepted"
    // error instead of tunnelling the events to the covered target. Capybara's
    // retry then re-finds and re-clicks once the obstruction is gone — which is
    // also what lets an in-flight async close (parked on its exit-animation
    // timer) complete before the next modal opens, instead of its stale
    // continuation closing the new one.
    // (…but for a drop-down's option, which a driver picks whatever is over its select, or clips it: ChromeDriver)
    if (opts && opts.interceptCheck && n === clicked) {
      const intercepted = clickInterceptionAt(n, modifiers || {}, true);
      if (intercepted) return intercepted;
    }
    // (…an element click, not one of an action chain's — Capybara's double click, a click with a key held, at an offset or
    // with a delay — but for an option no pointer reaches, which either picks)
    const mods = { __proto__: null, ...modifiers }, aimed = n !== clicked || (opts && !opts.actions) ? clicked : null;
    // (…a drop-down's own events its select's, one clipped away or covered too: ChromeDriver)
    if (n === clicked) n = pointerTarget(n, mods);
    // A Ruby-driven Capybara click is told what it left planned, which the Ruby side takes at once. A testdriver click
    // (`test_driver.click`) is JS-side and discards the return: the driver's normal drain takes it, exactly as for a
    // page-initiated `form.submit()` / nav.
    const chained = !opts || opts.actions;
    const release = pressAt(n, mods, aimed, !!(opts && opts.leavePending), chained);
    if (typeof release === 'object' && release !== null) return release;
    // (…now, or after the wall-clock delay Ruby keeps between the two: `clickFinish`)
    if (!mods.mouseDownOnly) return release === null ? null : release();
    pendingRelease = release;
    return { kind: 'partial' };
  };
  // The primary button pressed at `n`, at the point `mods` holds or its middle: its release, to be made — null where a
  // listener of the move there took this realm's document, or the frame's the point is in, away, and the refusal of an action
  // chain's (`chained`) whose element it lost (`lostToMove`).
  // A real user click first moves the pointer over the target — apps such as InstantClick use mouseover capture to
  // start link preload before the click handler prevents the native navigation — and then presses and releases the
  // primary button there, the press the `detail`th click of it (a double click's second is 2): every event of it the
  // engine's to sequence (pointer.rs `MousePointer`). Libraries listen on each: Tribute selects its menu item on
  // `mousedown`, FloatKit dismisses menus on a document `pointerdown`, SortableJS prefers the pointer events, flatpickr
  // opens on the press's focus — and the whole sequence is trusted, as a real browser's
  // (dom/events/Event-dispatch-redispatch.html).
  function pressAt(n, mods, aimed, leavePending, chained) {
    const point = pointerPoint(n, mods), detail = mods.detail || 1;
    const moved = chained ? movePointer(n, point) : movePointerInPage(n, point), refusal = chained ? lostToMove(n, point) : null;
    if (refusal !== null) return refusal;
    const at = staysAt(moved);
    if (at === null) return null;
    // (…what a click in a frame's document plans left for the drain: that navigable's, no intent of this realm's)
    const own = at.hooks === realmHooks;
    at.hooks.press(at.n, at.point, detail, own ? aimed : null);
    return () => releaseClick(at, point, detail, leavePending || !own);
  }
  function press(n, point, detail, aimed) {
    // (…what was planned before the press superseded (navigation_plan.rs), so the click handler can plan either if it
    // ends in `form.submit()` (Rails-UJS data-method / data-confirm chain) or a programmatic `link.click()` (Avo's filter
    // controller))
    dom.supersedePlanned();
    playPointer(POINTER_PRESS, n, point, 0, detail, aimed);
  }
  realmHooks.press = press;
  // The pointer moved to `n` at `point`, and on into the frame whose document is there (`frameAt`): where it comes to — the
  // hooks of that realm, its target and its point there, what the move answered — or null, a listener of it having taken
  // that realm's document away. (…a frame one took away is no more there: the pointer is on what is there now)
  // (…in the document that has it, wherever it is: `pointerHeld`)
  function movePointer(n, point, phases = 0) {
    const held = dom.pointerHeld(point.clientX, point.clientY);
    return held === undefined ? moveOver(n, point, phases) : hooksOf(realmGlobalOf(held[0])).movePointerTo(held[1], held[2], point, phases);
  }
  // …for an element click's press, which is where the pointer is in the page: where a listener of the move took the frame this
  // document is in away, or hid or moved it, on what is there now (Chrome 159; Firefox 162 presses there too, but where the
  // frame is gone, no one then).
  function movePointerInPage(n, point) {
    const before = dom.pointerInPage(point.clientX, point.clientY), at = movePointer(n, point);
    if (before === undefined) return at;
    const now = dom.pointerInPage(point.clientX, point.clientY);
    if (now !== undefined && now[1] === before[1] && now[2] === before[2]) return at;
    return hooksOf(realmGlobalOf(before[0])).pointerAt(before[1], before[2], point);
  }
  // Why an action chain — a right click, a double click — is refused of `n` once the pointer has moved to it at `point`:
  // a listener of the move took the frame its document is in away, or left that no box. An action finds its element anew, and
  // Chrome 159 and Firefox 162 raise. (…a hover, made by then, is not: Chrome, where Firefox raises.)
  function lostToMove(n, point) {
    if (!dom.documentFullyActive()) return { kind: 'stale' };
    if (!realmHooks.frameContainer || dom.pointerInPage(point.clientX, point.clientY) !== undefined) return null;
    return { kind: 'not_interactable', target: describeTarget(n), why: 'has no size in view' };
  }
  function moveOver(n, point, phases) {
    const there = pointedIn(point.clientX, point.clientY);
    dom.pointerFinds(nidOf(there));
    return comeTo(n, there, point, phases, true);
  }
  // …`there` what is under it, which `n` need not be (`pointerTargetOf`); `told`, this document's part of it: none of a
  // pointer still where it was.
  function comeTo(n, there, point, phases, told) {
    const frame = frameAt(n, point);
    if (frame !== null) {
      if (told) playPointer(POINTER_MOVE | POINTER_INTO_FRAME, n, point);
      const at = frame.hooks.movePointerTo(frame.x, frame.y, point, phases);
      if (at !== null) return at;
      if (!isConnected(n)) n = there = pointedIn(point.clientX, point.clientY);
      told = true;
    }
    const answer = told ? playPointer(POINTER_MOVE | phases, n, point) : 0;
    return dom.documentFullyActive() ? { hooks: realmHooks, n, there, point, answer } : null;
  }
  realmHooks.movePointerTo = (x, y, mods, phases) => {
    const n = pointedIn(x, y);
    if (n === null) return null;
    const found = dom.pointerFinds(nidOf(n));
    return comeTo(n, n, pointAt(x, y, mods), phases, found || (phases & POINTER_STILL) === 0);
  };
  // The rendering update's look at what is under the pointer, unmoved since it came there (pointer.rs `still_op`).
  realmHooks.pointerStill = () => {
    const place = dom.pointerStill();
    if (place !== undefined) hooksOf(realmGlobalOf(place[0]))?.stillPointer(place[1], place[2], modifierInit(place[3]));
  };
  realmHooks.stillPointer = (x, y, mods) => {
    const held = dom.pointerHeld(x, y), at = held === undefined ? { hooks: realmHooks, x, y } : { hooks: hooksOf(realmGlobalOf(held[0])), x: held[1], y: held[2] };
    at.hooks.movePointerTo(at.x, at.y, mods, POINTER_STILL);
  };
  // What the pointer is over at a viewport point, its document's root element where nothing is there: outside the viewport.
  const pointedIn = (x, y) => hitTest(x, y) || documentElementOf(globalThis.document);
  // …and where the pointer at `point`, on `n`, is, unmoved.
  function pointerIn(n, point) {
    const held = dom.pointerHeld(point.clientX, point.clientY);
    return held === undefined ? pointerOver(n, point) : hooksOf(realmGlobalOf(held[0])).pointerAt(held[1], held[2], point);
  }
  function pointerOver(n, point) {
    const frame = frameAt(n, point);
    return frame === null ? { hooks: realmHooks, n, there: n, point } : frame.hooks.pointerAt(frame.x, frame.y, point);
  }
  realmHooks.pointerAt = (x, y, mods) => pointerOver(pointedIn(x, y), pointAt(x, y, mods));
  realmHooks.hitTest = hitTest;
  // The frame whose document is what the pointer at `point`, on `n`, is over — its realm's hooks, and the point in its
  // viewport — or null: a pointer on an `<iframe>` is on what it shows there, of whatever origin (Chrome 159, Firefox 162),
  // and on the element where its document has no element there: a document of no root (Firefox; Chrome tells no one).
  function frameAt(n, point) {
    const realm = isFrameElement(n) || isPluginElement(n) ? frameRealmOf(n) : null;
    const hooks = realm == null ? undefined : hooksOf(realmGlobalOf(realm));
    if (!hooks) return null;
    ensureLayout(LAY_OUT_SHOWN);
    const at = dom.pointInFrame(nidOf(n), point.clientX, point.clientY);
    if (at === undefined) return null;
    const x = mathFloor(at[0]), y = mathFloor(at[1]);
    return hooks.hitTest(x, y) === null ? null : { hooks, x, y };
  }

  // Fire the window `load` event using the module-captured `Event` constructor
  // rather than the `window.Event` global. A test may legitimately `delete
  // window.Event` (dom/interface-objects.html does, for every DOM interface) —
  // a real browser still fires `load` because the UA's internal event machinery
  // doesn't depend on the page's mutable global. The WPT runner prefers this
  // helper over `new (window.Event)('load')` so a deleted global can't turn a
  // genuine result into a harness error.
  //
  // ONE window `load` per document load. Several places can be the one to fire it — the task "the end" queued
  // (`realmHooks.taskOfTheEnd`), a settled delay's, the realm builder for a frame — and which one gets there first depends on
  // how the document was created: whoever arrives first fires, the rest are no-ops, so a page never sees the event twice.
  // Returns whether this call is the one that fired.
  // HTML "the end", its last steps: once nothing delays the load event — the document's sheets and frames, flushed here —
  // its readiness `complete`, then its load at the window, then `pageshow`, in one task — each step the engine's to
  // decide and to order (document_lifecycle.rs `docLoadNext`), the bindings firing what it names. (…a gate's work that
  // throws stopping none of the others)
  hostSteps.fireWindowLoad = () => loadSteps(0);
  // …from `phase` on: whether its load fired.
  function loadSteps(phase) {
    const doc = globalThis.document;
    const runGate = (id, work) => { try { runLoadGate(id, work); } catch (_) {} };
    for (;;) {
      const next = dom.docLoadNext(phase, runGate), what = next % 16;
      phase = (next - what) / 16;
      switch (what) {
        case DOC_LOAD_FIRED:
          return true;
        case DOC_LOAD_OVER:
          return false;
        case DOC_LOAD_CONTENT_LOADED:
          fireContentLoaded(dom.docState(nidOf(doc), DOC_GENERATION));
          break;
        // (…its style resolved and the images it uses fetched first — a `background-image`'s, a `list-style-image`'s, a
        // `content` image's, a cursor's — and the faces its text uses begun loading, which it waits for in turn:
        // font-face.js `loadUsedFonts`)
        case DOC_LOAD_FLUSH:
          flushCssImages();
          realmHooks.loadUsedFonts();
          break;
        case DOC_LOAD_LOOK:
          realmHooks.resumeLazyLoads();
          break;
        // (…the parent's load, which this one may have delayed, asked about again — `complete` first where this one was
        // aborted, its readiness left behind its DOMContentLoaded)
        case DOC_LOAD_ASK_PARENT:
          finishAbortedParser(doc);
          askParentAboutLoad();
          break;
        case DOC_LOAD_READY:
          readinessChanged(doc);
          break;
        // HTML fires the document's load event AT THE WINDOW with the "legacy target override flag" set, which leaves
        // `currentTarget` the window but makes `target` the DOCUMENT (Chrome: `event.target.constructor.name` is
        // `HTMLDocument`). Page code that routes on `event.target` — jQuery's delegation, any `if (e.target === document)`
        // guard — reads it.
        case DOC_LOAD_FIRE: {
          const svgs = dom.svgsHearingLoad();
          for (let i = 0; i < svgs.length; i++) if (listenersOf(svgs[i])?.load) fireEvent(svgs[i], new Event('load'));
          const ev = new Event('load');
          eventState(ev).legacyTargetOverride = true;
          fireEvent(globalThis, ev);
          break;
        }
        // …then `pageshow`
        case DOC_LOAD_SHOW:
          if (showsAfterContainer(phase)) return true;
          firePageTransitionEvent('pageshow', globalThis);
          break;
        // …and HTML "completely finish loading": the declarative refresh that waited for it begun — as a task of its own,
        // after those its load queued: its container's `load` ("completely finish loading" queues the iframe load event
        // steps) and the parent's load that waited for it, which a frame's navigation begun first would delay again (HTML
        // leaves the order to the refresh's parallel wait; Chrome and Firefox: the parent's `load` before a 0-delay refresh
        // navigates the frame, rv-end-probe `a15_refresh0`)
        case DOC_LOAD_FINISH: {
          const refresh = dom.docFinishLoading(nidOf(doc));
          if (refresh !== null) realmHooks.setTimeout(() => startRefresh(refresh), 0);
          break;
        }
        // (…its FontFaceSet pending on the environment no more: CSS Font Loading, "the document is still loading")
        case DOC_LOAD_FONTS:
          realmHooks.fontsEnvironmentSettled(doc);
          break;
        case DOC_LOAD_ENTRY:
          realmHooks.queueNavigationEntry();
          break;
        default:
          return false;
      }
    }
  }
  // …the page's, where no document of the host's loads into its realm (v8_runtime.rb `init_page_realm`): HTML "create a
  // new browsing context and document", its URL about:blank and its mode quirks.
  hostSteps.makeInitialAboutBlank = function () {
    hostSteps.updateLocation('about:blank');
    setCompatMode(globalThis.document, 'quirks');
  };
  // …and a new window's initial about:blank, which no parse makes (HTML "create a new browsing context and document"):
  // completely finished loading as it is made, its readiness `complete` from the first — no `load` nor `pageshow`,
  // which only "the end" of a parse fires (Chrome and Firefox measured: none at `open(url)`'s window before its
  // navigation's document, none at `open()`'s), nor any later (document_lifecycle.rs `docCompleteInitial`).
  hostSteps.completeInitialDocument = function () {
    const doc = globalThis.document;
    // (…its initial about:blank — until `document.open()`: the engine's, `STATE_INITIAL_ABOUT_BLANK` — whose Window the
    // navigation it was opened for, to a document of its origin, keeps: document_init.rs `keeps_window`)
    setStateBit(doc, STATE_INITIAL_ABOUT_BLANK, true);
    dom.docCompleteInitial(nidOf(doc));
  };
  // …and a frame's initial about:blank (HTML "create a new child navigable"), its load fired by its build already.
  realmHooks.markInitialAboutBlank = () => setStateBit(globalThis.document, STATE_INITIAL_ABOUT_BLANK, true);
  // HTML's shared declarative refresh steps for this document and `input` — a `<meta http-equiv=refresh>`'s content
  // (`meta`), a `Refresh` header's value — the engine's (declarative_refresh.rs): its navigation once its delay is up
  // from the later of the document's load and now, the element's insertion.
  function declarativeRefresh(input, meta) {
    const due = dom.declarativeRefresh(nidOf(globalThis.document), String(input), meta);
    if (due !== null) startRefresh(due);
  }
  // …its delay begun, its navigation once it is up, where it still stands.
  function startRefresh(begun) {
    realmHooks.setTimeout(() => {
      const url = dom.refreshDue(begun[1]);
      if (url !== undefined) realmHooks.declarativeRefresh(url);
    }, begun[0]);
  }


})();

// What a realm that is no secure context takes away, as the bundle has made it (secure-context.js).
captureSecureContextHolders();
// Every interface a generated binding takes is registered once all the modules have run (webidl.js).
assertInterfacesRegistered(INTERFACES_TAKEN);
// …and the platform's functions read as a browser's own (engine.js `installPlatformToString`).
installPlatformToString();
