// DOM node classes — Node + Text + Comment + Element +
// DocumentFragment + ShadowRoot + Document + Range +
// their own steps.
//
// Every node is a slot in the engine's arena (`nidOf`, node-identity.js, which its handle is named
// by: handles.js); its parent and children are the engine's (`parentOrHostOf` / `childNodesOf` read them), and its listeners
// its handle's (events.js `listenersOf`). Element adds
// its attribute store (`attrsOf`: lower-cased attribute name → string value) and the
// usual IDL surface plus `dispatchEvent` / `addEventListener` from
// the bridge's capture/target/bubble walker.
//
// Mutual references between classes resolve through shared module
// scope. The host's fns are the host object's (engine.js `hostObject`);
// the realm's globals (`globalThis.document`, etc.) are spelled explicitly
// through `globalThis`.

import { SANDBOXED_FORMS, opaqueOriginRefusal, realmURL, sandboxed } from './document-origin.js';
import {
  NODE_ELEMENT, NODE_ATTRIBUTE, NODE_TEXT, NODE_CDATA, NODE_COMMENT, NODE_DOC, NODE_DOCTYPE, NODE_FRAGMENT, NODE_PI, HTML_NS, SVG_NS, MATHML_NS, XLINK_NS, isHtml, isSvg
} from './constants.js';
import { obtainHost } from './obtain-host.js';
import { agentGlobals, hostTask, platformDateNow, queueTask } from './timers.js';
import {
  defineComment,
  defineDOMTokenList,
  defineNodeFilter,
  defineNodeIterator,
  defineSVGAnimatedString,
  defineTreeWalker,
  defineValidityState,
  defineAbstractRange,
  defineNodeRange,
  defineAttr,
  defineCDATASection,
  defineCharacterData,
  defineCaretPosition,
  defineCustomStateSet,
  defineDocument,
  legacyDocument,
  defineDOMStringMap,
  defineElementInternals,
  defineDocumentFragment,
  defineDocumentType,
  defineDOMImplementation,
  defineElement,
  defineHTMLAllCollection,
  defineNode,
  defineProcessingInstruction,
  defineRange,
  defineShadowRoot,
  defineStaticRange,
  defineText,
  defineXMLDocument,
  defineHTMLDocument,
  REFLECT_KEYWORDS_CONTENT_EDITABLE,
  REFLECT_KEYWORDS_DIR
} from './generated/bindings.js';
import {
  IntrinsicDate,
  PLATFORM,
  arrayIndex,
  brandKey,
  callbackRetired,
  ceEnter,
  ceLeave,
  makeSlots,
  registerInterface,
  IntrinsicPromise,
  rejectedPromise,
  resolvedPromise,
  slotsOf,
  toDOMString,
  NO_ARGUMENTS,
  reflectConstruct,
  objectCreate,
  replaceObservableArray,
  withheldTrap
} from './webidl.js';
import { appendEdge, childIndexOf, currentEdgeGen } from './tree.js';
import { inConnectWalk, subtreeRemoved, discardBrowsingContext, frameRealmOf } from './handles.js';
import {
  FN_COMMIT_PENDING, FN_CONTEXT_READY, FN_HISTORY_REPLACE, FN_LOAD_FIRED, FN_URL_HISTORY, frameNavigationFinalized, FC_LOADED, FC_NAV,
  frameNavHas, isFrameElement, isPluginElement, setFrameContent, setFrameNav, takeFrameNavUrl
} from './frame-nav.js';
import { blobContent } from './blob.js';
import { dispatchEvent, dispatchEventForUserAction, fireCheckableActivation, fireEvent } from './dispatch.js';
import { setSlotChangeFirer, engineWritten, hooksWhereItIs } from './mutation-observer.js';
import { bumpSettleGen, currentTreeGen, markLayoutDirty } from './generations.js';
import {
  registerNativeElement, registerNativeNode, doctypeField, arenaAttachShadow, shadowIs, setShadowIs,
  SHADOW_DELEGATES_FOCUS, SHADOW_MANUAL_SLOTS, SHADOW_CLOSED, SHADOW_CLONABLE,
  SHADOW_SERIALIZABLE, SHADOW_DECLARATIVE, SHADOW_INTERNALS, registerBeside, REALM as NATIVE_REALM, foreignRealmOf,
  nodesAbroad, hasState, setStateBit,
  syncCustomStates, assignedSlotOf, assignedNodesOf, assignManual,
  STATE_DESIGN_MODE, STATE_HIDDEN,
  STATE_DIRTY_BY_USER,
  validityFlagsOf, willValidateOf, validationMessageOf,
  setCustomValidityOf, sanitizedValueOf, valueEdited,
  liveValueOf, rareDataOf, realmMember, sameObject, relativeOf, childCountOf, childAtOf,
  RELATIVE_PARENT, RELATIVE_ROOT, RELATIVE_SHADOW_INCLUDING_ROOT,
  RELATIVE_PARENT_ELEMENT, RELATIVE_FIRST_CHILD, RELATIVE_LAST_CHILD, RELATIVE_PREVIOUS, RELATIVE_NEXT,
  RELATIVE_FIRST_ELEMENT, RELATIVE_LAST_ELEMENT, RELATIVE_PREVIOUS_ELEMENT, RELATIVE_NEXT_ELEMENT, RELATIVE_DOCTYPE, svgAncestorOf, nodeDocumentOf, setNodeDocumentOf,
  templatesIn, imageElementsIn, STATE_UPGRADED, STATE_PRECUSTOMIZED, STATE_CUSTOM, setTemplateContentOf, serializedXml,
  sheetOwnersIn, sheetOfOwner, childElementsOf, LINK_STYLESHEET, linkTypesOf,
  changeChildrenOf, moveChildOf, shadowHostJoined, makingObjectOf, makingEngineObject, parentNodeOf, nextSiblingOf, parentOrHostOf, hostOf, dataOf, previousSiblingOf, shadowRootOf, templateContentsOf, setIsValue, setSelectedFiles, setLiveValue, getAttribute, getAttributeNS, hasAttribute, attrKeyOf, BY_NS, makingRealmOf, documentRealmOf, domOf, inRealm, adoptIntoThisRealm, selectMovedOf, selectChangedOf, cssZoomOf
} from './native-query-shadow.js';
import { isConnected, isScriptElement, findById } from './walk.js';

import { reflectEnum, setAttributeWriters } from './reflect.js';
import { documentBaseURL, documentEncoding, documentURL, parseDocumentURL, resolveURLValue } from './base-url.js';
import { logError } from './console.js';
import { selectAll, selectFirst, matchesSelector, closestSelector }   from './selectors.js';
import {
  isUnskippedNode, feedStyleEngineSheets, styleEngineTransparent,
  scrollElement, scrollOffsetOf, styleEnginePaddingEdgeBox, styleEngineScrollingElement,
  visibilityHidden, styleElementIsCss, fetchedSheet, ownerSheet, styleEngineRangeText
} from './cascade.js';
import { customElements as globalCERegistry, askedRegistry, shadowRootRegistry, registryForElement, documentRegistry, TRACKING_NULL, lookupCEDefinition, globalDefinitionOf, ctorHasAnyDefinition, ceStackView, upgradeElement, registryCodeOf, CE_CONSTRUCTING, isValidCustomElementName, isFormAssociatedCustomElement, becomeCustom, markFailed, hasFormAssociatedCustomElements, setFormAssociatedReset, ceEnqueueUpgradesIn, ceEnqueueUpgradesOf, hasAnyCEDefinitions, fireCEDisconnect, fireCEMoveReactions, fireCEHook, FORM_RESET_CALLBACK, resetFormStateIn, resetCustomElementFormState, resetDisabledStatesFrom, resetFormOwnersNamedIn, FACE_FORM_OWNER, FACE_DISABLED_STATE, queueBackupReactions, setSelectedContentUpdater, askForReset, optionSelectednessSet, selectAnswered, selectReconciled, runSelectednessAlgorithm, finalizeSelectOptions, FINALIZE_INSERTED, FINALIZE_CLONED, ceRegistryOf, setCeRegistryOf } from './custom-elements.js';
import { FORM_LOCKED_FOR_RESET, elementFlag, setElementFlag } from './element-flags.js';
import {
  isContenteditable, optionsChanged, controlLiveValue, setControlLiveValue,
  moveTextEntryCursor, controlEdited, fireSelect, selectCoordinate, inputTypeState, markUserValidity,
  formControlElements, formForControl, isActuallyDisabled, isLabelableControl,
  labelsFor, forgetSelectedCoordinate
} from './form-helpers.js';
import { inlineStyleOf } from './style-proxy.js';
import { attributeStyleMapOf, computedStyleMapOf } from './typed-om.js';
import { markupOf, parserInput, plainInput, sanitizerOf } from './sanitizer.js';
import { trustedAttribute, trustedAttributeNode, trustedHTML, trustedInput, trustedLegacyInput, trustedMarkup, trustedOptions, trustedScriptURL, trustedText } from './trusted-types.js';
import { liveHTMLCollection, liveNodeList, liveRadioNodeList, nodeList, childNodeList, liveNamedNodeMap }   from './dom-collections.js';
import { isHtmlDocument }                                             from './mime.js';
import { resetBitmap } from './canvas.js';
import { hasImageRequest } from './image-request.js';
import { hidePopover, popoverTargetSteps, showPopover, togglePopover } from './popover.js';
import { autofocusInsertionSteps, parserAutofocusStep } from './autofocus.js';
import { ensureInView, rectOf, clientRectsOf, clientBox, viewportSize, contentExtent, laidOutExtent, paddingEdgeOffset, offsetsOf, scrollIntoView, ensureLayout, caretRectOf, forgetCaretMove, rangeRectsOf, rangeBoundingRectOf } from './layout.js';

import { formDataEntries, isFormData, submissionFormData }             from './form-data.js';
import { keepSubmission } from './navigation.js';
import { mediaCreated, mediaSrcChanged, runSourceInsertionStep } from './media.js';
import { takeHostBitmaps }                                            from './bytes.js';

import {
  BeforeUnloadEvent, ClipboardEvent, CommandEvent, CompositionEvent, ContentVisibilityAutoStateChangeEvent, CustomEvent, DeviceMotionEvent,
  DeviceOrientationEvent, DragEvent, Event, EventTarget, FocusEvent, HashChangeEvent, InputEvent, KeyboardEvent,
  MessageEvent, MouseEvent, PointerEvent, StorageEvent, SubmitEvent, TextEvent, UIEvent, createBeforeUnloadEvent,
  createTextEvent, dispatchWithOnHandler, eraseListenersAndHandlers, eventState, installEventHandlerAttrs,
  setScopeFormOwnerResolver, syncInlineEventHandler
} from './events.js';
import { DataTransfer, dataTransferStore, heldCopy, setDataTransferMode, setEffectAllowed } from './data-transfer.js';
import { serializeChildren, serializeChildrenWithShadow, serializeElement } from './html-serialize.js';
import { asciiLower } from './ascii.js';
import { KNOWN_HTML_TAGS } from './html-element-names.js';
export { asciiLower };
import { constructedSheetOf, newStyleSheetList, ownedStyleSheet, sheetOwnerOf } from './cssom.js';
import { xpathEvaluatorBase } from './xpath.js';
import { bodyOf, documentElementOf, headOf, htmlElementOf } from './document-tree.js';
import { installHtmlStreams } from './html-streams.js';
import { installHtmlTreeBuilder } from './html-tree-builder.js';
import { installXmlParser } from './xml-parser.js';
import { animateElement, animationsForElement, animationsForRoot, documentTimeline } from './web-animations.js';
import { DOMRect, rectList } from './geometry.js';
import { DOMException, retiredCallbackError } from './dom-exception.js';
import { attrOwnerOf, attrOwnValueOf, attrStoreKeyOf, attrsOf, bindAttr, isNodeObject, localNameOf, markNodePrototype, piAttributesOf, piTargetOf, setAttrOwnValue, setPIAttributes, stampAttr, stampPI, stampShadowRoot, namespaceOf, nidOf, nodeArgOf, nodeObjectTypeOf, nodeTypeOf, prefixOf, setPrefix, stampNamedNode, stampNode, stampNodeProxy, tagOf, isShadowRoot } from './node-identity.js';
import { LAY_OUT_SHOWN } from './generated/engine/walk_ops.js';
import { HTML_DOCUMENT_BRAND, XML_DOCUMENT_BRAND } from './generated/engine/document_state.js';
import { ceInitializedOf, contentTypeOf, currentScriptOf, focusedElementOf, hasNoBrowsingContext, isDiscarded, isHTMLDocumentObject, isQuirksDocument, isXMLDocumentObject, lastModifiedOf, readyStateOf, referrerOf, setContentType, setReadyState, defaultViewOf } from './document-state.js';
import {
  builtList, dom, engineOf, hooksOf, hostNamespace, hostObject, hostSteps, isSameOriginDomainWindow, keysOf, listConcat,
  listAt, listBuild, listFilter, listFirst, listFrom, listIndexOf, listJoin, listMap, listPop, listPush, listReduce,
  listSlice, listSome, newList, objectFromList, pageList, rawWindowOf, realmGlobalOf, realmHooks, realmOfGlobal,
  stepsOf
} from './engine.js';
import {
  InternalMap, InternalSet, InternalWeakMap, InternalWeakSet, mathMax, mathRound, numberIsNaN, objectAssign,
  objectEntries, objectFreeze, objectGetPrototypeOf, objectHasOwn, objectHasOwnProperty, objectKeys, reflectApply,
  reflectSetPrototypeOf, stringIncludes, stringIndexOf, stringSlice, regExpTest, stringStartsWith, stringReplaceAll
} from './intrinsics.js';
import {
  CLIPBOARD_EVENT, WRITE_SELECTION, SELECT_ALL, BEFORE_INPUT, EDITED, HOST_EDIT, HOST_FRAGMENT, HOST_HISTORY, MARKUP_TEXT, TRANSFER,
  RANGES, TARGET_CONTROL, TARGET_HOST, SELECT_ALL_TEXT, SELECT_ALL_CONTENTS, SELECT_ALL_EMPTIED
} from './generated/engine/editing_commands.js';
import {
  CLASSES as BY_CLASSES, TAG_NS as BY_TAG_NS, TAG as BY_TAG, FORMS as BY_FORMS, IMAGES as BY_IMAGES, LINKS as BY_LINKS,
  SCRIPTS as BY_SCRIPTS, ANCHORS as BY_ANCHORS, EMBEDS as BY_EMBEDS, NAME as BY_NAME, GATE_WINDOW, GATE_DOCUMENT
} from './generated/engine/collections.js';
import {
  ADD as TOKEN_ADD, REMOVE as TOKEN_REMOVE, TOGGLE as TOKEN_TOGGLE, REPLACE as TOKEN_REPLACE, EMPTY_TOKEN
} from './generated/engine/token_list.js';
import {
  REMOVE as ATTR_REMOVE, REMOVE_NS as ATTR_REMOVE_NS, REMOVE_KEY as ATTR_REMOVE_KEY, STEP_SELECTED, STEP_SELECTEDNESS,
  STEP_FRAME_MARGINS, STEP_FRAME_SRC, STEP_LOADING, STEP_FILES, STEP_BACKUP, STEP_REMOVED, STEP_POPOVER, STEP_LINK_RESOURCE,
  STEP_PICTURE_SOURCE, STEP_PLUGIN
} from './generated/engine/attributes.js';
import { ATTR_NAV_NO_ENTRY, ATTR_NAV_FRAGMENT, ATTR_NAV_REPLACE, LAZY_INITIAL, LAZY_ATTRIBUTES, SRC_NAVIGATES } from './generated/engine/frame_navigation.js';
import {
  CHECKABLE as ACTIVATION_CHECKABLE, CHECKABLE_CHANGED as ACTIVATION_CHECKABLE_CHANGED, PICKER as ACTIVATION_PICKER,
  IMAGE as ACTIVATION_IMAGE, SUBMIT as ACTIVATION_SUBMIT, RESET as ACTIVATION_RESET, SUMMARY as ACTIVATION_SUMMARY,
  INVOKER as ACTIVATION_INVOKER, LABEL as ACTIVATION_LABEL, HYPERLINK as ACTIVATION_HYPERLINK, PASSES as ACTIVATION_PASSES, INVOKE_POPOVER_COMMAND,
  INVOKE_DIALOG_COMMAND, INVOKE_POPOVER_TARGET
} from './generated/engine/activation.js';
import { FORM_PLANNED, FORM_PLANNED_TURN, FORM_PLANNED_OWN, FORM_POPUP_REFUSED, FORM_POPUP_BLOCKED, FORM_NEW_WINDOW, FORM_FORBIDDEN, FORM_JAVASCRIPT } from './generated/engine/navigation_plan.js';
import {
  SUBMIT_METHOD, SUBMIT_BEGIN, SUBMIT_ABORT, SUBMIT_REFUSED, SUBMIT_VALIDATE, SUBMIT_EVENT, SUBMIT_ENTRY_LIST,
  SUBMIT_PLAN
} from './generated/engine/form_entries.js';
import {
  TAB_INDEX as REFLECT_TAB_INDEX, TRANSLATE as REFLECT_TRANSLATE, WRITING_SUGGESTIONS as REFLECT_WRITING_SUGGESTIONS,
  HIDDEN as REFLECT_HIDDEN, ACCESS_KEY_LABEL as REFLECT_ACCESS_KEY_LABEL, AUTOCAPITALIZE as REFLECT_AUTOCAPITALIZE,
  AUTOCORRECT as REFLECT_AUTOCORRECT, SPELLCHECK as REFLECT_SPELLCHECK, DRAGGABLE as REFLECT_DRAGGABLE
} from './generated/engine/reflect.js';
import { ATTACH_REUSE, DECLARATIVE_NULL_REGISTRY } from './generated/engine/custom_elements.js';
import {
  STEPS_OPEN as MARKUP_STEPS_OPEN, STEPS_WRITE as MARKUP_STEPS_WRITE, STEPS_CLOSE as MARKUP_STEPS_CLOSE, MARKUP_RETURN,
  MARKUP_GO, MARKUP_AT_SCRIPT, MARKUP_OPEN_FIRST, MARKUP_THROW_XML, MARKUP_THROW_ORIGIN
} from './generated/engine/document_lifecycle.js';
import { INDETERM as QUERY_INDETERM, STATE as QUERY_STATE, VALUE as QUERY_VALUE } from './generated/engine/command_state.js';

// (…mutation.rs: `REMOVED_NOT_A_CHILD`, and the flags a change returns with — `CHANGE_*`)
import { REMOVED_NOT_A_CHILD, CHANGE_CONNECTED, CHANGE_REFUSED, CHANGE_MISPLACED, CHANGE_ASKS_RESET, CHANGE_PICTURE_SOURCES } from './generated/engine/mutation.js';

// (…how a change is made: by `setAttribute`, `setAttributeNS`, the null namespace's value set — a dataset's —, the value
// under a key — an Attr's —, an Attr bound, and the removals by qualified name, by namespace, by key)
import {
  SET as ATTR_SET, BY_PAGE as ATTR_BY_PAGE, SET_NS as ATTR_SET_NS, SET_NULL_NS as ATTR_SET_NULL_NS, SET_KEY as ATTR_SET_KEY, BIND as ATTR_BIND
} from './generated/engine/attributes.js';

// (…character_data.rs)
import { OFFSET_PAST_DATA, TOO_LONG } from './generated/engine/character_data.js';

// (…the documents to ask, the order, and whether the user is asked, the engine's: unload_walks.rs, which raises each
// one's unload counter as it is asked and lowers it after — the user asked once, for the first document whose handlers
// want it asked (`fireBeforeUnload`), none where `shown`: a check this walk is part of asked already — and, as it ends,
// names those whose own handlers removed their frames, destroyed then: HTML "destroy a child navigable", which their
// removal left to it with their scripts on the stack)
// What it came to (`promptVerdict`): the user not asked, confirming, declining — which the driver's dialog policy answers
// (Browser#handle_modal: a `dismiss_confirm`'s block declines, else it confirms) — or the root's frame removed by a
// handler.
import { PROMPT_SHOWN, PROMPT_CANCELED, PROMPT_REMOVED } from './generated/engine/unload_walks.js';
import { REQUEST_INACTIVE, REQUEST_ALLOWED } from './generated/engine/fullscreen.js';

// …and its steps (`teardownNext`), each of a realm: its document unloaded — its pagehide and unload fired, its controls'
// state taken for the entry it leaves — or its realm disposed, its WindowProxies kept.
import { STEP_EVENTS, STEP_SAVE, STEP_DISPOSE, STEP_KEEP_PROXIES, STEP_BITS } from './generated/engine/unload_walks.js';

// The steps a change asks of the bindings (attributes.rs `STEP_*`), the attribute's local name `n`, its value `old`
// before and `next` after (null for none).
import { STEP_IMAGE, STEP_SCRIPT, STEP_SHEET, STEP_NAMED } from './generated/engine/attributes.js';

// (…1 << 6 the engine's alone: a dialog's `open` come or gone runs its setup or cleanup steps, attributes.rs `change`)
import { STEP_CANVAS, STEP_DETAILS, STEP_DETAILS_NAME } from './generated/engine/attributes.js';

// (…1 << 14 the engine's alone: a picture's sources' images marked, attributes.rs `STEP_PICTURE`)
import { STEP_MEDIA_SRC, STEP_USE, STEP_HANDLER, STEP_FORM_OWNER } from './generated/engine/attributes.js';
import { STABLE as IMAGE_STABLE, PARSED as IMAGE_PARSED, RESUMED as IMAGE_RESUMED, MADE as IMAGE_MADE } from './generated/engine/image_requests.js';
export { IMAGE_STABLE, IMAGE_PARSED, IMAGE_MADE };

// What the document open steps answer (`docOpen`): its readiness changed, its URL moved, its script-created parser
// streams, and which parse that is (`OPENED_PARSER_SHIFT` up).
import {
  OPENED_READY_CHANGED, OPENED_URL_MOVED, OPENED_STREAMING, OPENED_LOAD_RELEASED, OPENED_PARSER_SHIFT
} from './generated/engine/document_lifecycle.js';

// `setDomain`'s refusals (realm_location.rs `domain_to_set`): an opaque origin or a sandboxed document, a value that is
// no host — and, any other, one the effective domain is not a subdomain of.
import { DOMAIN_OPAQUE, DOMAIN_UNPARSED } from './generated/engine/realm_location.js';

// The traversals the engine runs (traversal.rs `traverse`), by number: a TreeWalker's.
import {
  PARENT_NODE as TRAVERSE_PARENT_NODE, FIRST_CHILD as TRAVERSE_FIRST_CHILD, LAST_CHILD as TRAVERSE_LAST_CHILD,
  NEXT_SIBLING as TRAVERSE_NEXT_SIBLING, PREVIOUS_SIBLING as TRAVERSE_PREVIOUS_SIBLING,
  NEXT_NODE as TRAVERSE_NEXT_NODE, PREVIOUS_NODE as TRAVERSE_PREVIOUS_NODE
} from './generated/engine/traversal.js';

// A command's steps and what goes round its edit (editing_commands.rs `command_step_value`, `TRANSFER` / `RANGES`), who
// asks it (`BY_SCRIPT` or `BY_USER`, the user's keys), and where the selection goes after its edit (`Caret`, by
// `editCommand`).
import { BY_SCRIPT, BY_USER, CARET_KEEP, CARET_AROUND, CARET_MOVED, CARET_BACKWARD } from './generated/engine/editing_commands.js';

// A scroll's events (scrollIntoView / scrollTo / scrollBy on any node, a driver's scroll): the
// signal DLoadMore-shaped sentinels and scroll-driven UI swaps gate on. The box scrolled is one of its document's
// pending scroll and scrollend event targets — the engine's (scroll_events.rs, queued by scroll_boxes.rs `scroll_move`),
// the document's own — COALESCED, one of each per scroller however many times its offset moved, and fired at the next
// rendering update's "run the scroll steps" (CSSOM View), never from the setter: an SPA notices both a scroller nudged
// twice in one task delivering two events, and an event reaching listeners mid-task. (Turbo's `ScrollObserver` records
// `pageYOffset` into the CURRENT history entry on every `scroll`; delivered synchronously, the `scrollTo(0, 0)` of its
// own visit raced the identifier swap and overwrote the OUTGOING page's saved position, so `go_back` restored the top
// and a lazy `<turbo-frame>` below the fold never loaded.)
//
// The steps TAKE the list before firing anything: a scroll a listener makes — or a microtask of its, as a promise
// awaiting the `scroll` resolves — is pending for the next update's, and is not coalesced into an event this one is
// about to fire (WPT scrollend-event-fired-after-instant-scroll-in-microtask: its `scrollend` was lost). Each one's
// `scroll` and then its `scrollend`, before the next one's (Chrome 159; Firefox 162 too, of what a script scrolled).
// The VIEWPORT's fire at the document and bubble, which is how they reach window listeners (a second
// explicit window dispatch made a window CAPTURE listener fire twice and reported `e.target` as the window where Chrome
// says the document); any other scroller's — the body in standards mode, which is no scrolling element, among them —
// fire at it alone and do not bubble (Chrome: a listener on document or window counts ZERO for an inner pane's). A
// scroller REMOVED since keeps its events: the steps have no connectedness test, and Chrome 151 fires both for a box
// scrolled and removed in the same task. `scrollend` is never cancelable.
realmHooks.runScrollSteps = function () {
  const doc = globalThis.document;
  if (!doc) return;
  const targets = dom.takeScrollEvents(nidOf(doc));
  for (let i = 0; i < targets.length; i++) {
    fireScrollEvent(doc, targets[i], 'scroll');
    fireScrollEvent(doc, targets[i], 'scrollend');
  }
};
function fireScrollEvent(doc, target, type) {
  try {
    fireEvent(target, new Event(type, { __proto__: null, bubbles: target === doc, cancelable: false }));
  } catch (_) {}
}

// Used by `ChildNode.before/after/replaceWith` + `ParentNode.append
// /prepend` to accept strings (auto-wrap as Text) alongside nodes.
// WebIDL `(Node or DOMString)` coercion used by the ChildNode/ParentNode
// variadic methods: an actual Node passes through (any node type — a doctype
// must reach insertion so the validity check can throw, not be stringified);
// everything else becomes a Text node of its string value (null → "null",
// undefined → "undefined", per the IDL DOMString conversion).
function toNode(v, doc) {
  if (isNodeObject(v)) return v;   // (…an object inheriting from a node is no node: a string to be)
  return nodeMadeFor(doc, NODE_TEXT, String(v));
}
// https://dom.spec.whatwg.org/#converting-nodes-into-a-node — collect the
// variadic args into a single node: one item stays as-is, several are wrapped
// in a DocumentFragment so the caller inserts them in one operation. Both the
// fragment and a string's Text are `node`'s document's: made in the main one,
// another document's nodes were adopted into it and back on their way in.
function convertNodesIntoNode(nodes, node) {
  const doc = nodeTypeOf(node) === NODE_DOC ? node : nodeDocumentOf(node);
  if (nodes.length === 1) return toNode(nodes[0], doc);
  const frag = nodeMadeFor(doc, NODE_FRAGMENT);
  for (let i = 0; i < nodes.length; i++) { const n = nodes[i]; appendChild(frag, toNode(n, doc)); }
  return frag;
}

// The element lists named by a filter (collections.rs): the scope's descendant elements in tree order that the engine's
// filter takes — `getElementsByClassName` (an ordered set of classes, ASCII case-insensitive in a quirks-mode document),
// `getElementsByTagNameNS` (namespace "*" any, "" / null none, else exact; local name "*" any, else exact) and
// `getElementsByTagName` ("*" any; in an HTML document the search ASCII-lowercased for an HTML element and compared
// with its actual qualified name), the document's legacy collections and `getElementsByName`. Plain Arrays; the live
// collections wrap them.
function collectBy(scope, kind, a, b) {
  return dom.elementsBy(nidOf(scope), kind, a, b);
}
// (…the class names matched in the mode of the scope's document, which the engine reads: `document_mode`)
function collectByClassName(scope, classNames) {
  const doc = nodeTypeOf(scope) === NODE_DOC ? scope : nodeDocumentOf(scope);
  return collectBy(scope, BY_CLASSES, String(classNames), doc ? nidOf(doc) : -1);
}
export function collectByTagNameNS(scope, namespace, localName) {
  const ns = namespace === '*' ? '*' : (namespace == null || namespace === '' ? null : String(namespace));
  const local = String(localName);
  const found = collectBy(scope, BY_TAG_NS, ns, local);
  // (…a lone surrogate or U+FFFD, which the arena's names hold lossily, compared again exactly)
  if (!regExpTest(LOSSY_NAME, local) && !(ns && regExpTest(LOSSY_NAME, ns))) return found;
  return listFilter(found, (el) => (local === '*' || localNameOf(el) === local) && (ns === '*' || (namespaceOf(el) ?? null) === ns));
}
// `htmlDoc` (whether to ASCII-lowercase the search for HTML-namespaced elements) is bound by the LIVE collection at
// CREATION time per WHATWG "list of elements with qualified name" — moving the root into a differently-HTML document
// must NOT change an existing list. Non-live callers omit it and get the scope's current document.
function collectByTagName(scope, tag, htmlDoc) {
  if (htmlDoc === undefined) htmlDoc = isHtmlDocument(nodeDocumentOf(scope));
  const name = String(tag);
  const found = collectBy(scope, BY_TAG, name, htmlDoc);
  if (!regExpTest(LOSSY_NAME, name)) return found;
  const lower = htmlDoc ? asciiLower(name) : name;
  return listFilter(found, (el) => (prefixOf(el) ? prefixOf(el) + ':' + localNameOf(el) : localNameOf(el)) === (namespaceOf(el) === HTML_NS ? lower : name));
}
// A lone surrogate or U+FFFD: what the arena's names, UTF-8, hold lossily.
const LOSSY_NAME = /[\ud800-\udfff\ufffd]/;

// Pre-insertion "adopt" step (https://dom.spec.whatwg.org/#concept-node-pre-insert
// step 2): a node inserted into `parent` is first adopted into `parent`'s
// node document, which re-tags the subtree's `ownerDocument` AND detaches it
// from any previous parent. A same-document insert is just a detach (no
// subtree walk). Shared by appendChild / insertBefore / replaceChild so all
// three honour the adoption that the WPT Node-appendChild "Adopting an orphan
// / non-orphan" cases (and real cross-document grafting) depend on.
export function adoptIntoParent(parent, node) {
  const destDoc = destinationDocument(parent);
  if (destDoc && nodeDocumentOf(node) !== destDoc && nodeTypeOf(destDoc) === NODE_DOC) {
    adoptNode(destDoc, node);
  } else {
    // (…its parent — a shadow root has none: its host is no parent to take it out of)
    const from = parentNodeOf(node);
    if (from) removeChild(from, node);
  }
}
// The document a node inserted into `parent` is adopted into.
function destinationDocument(parent) {
  return nodeTypeOf(parent) === NODE_DOC ? parent : nodeDocumentOf(parent);
}
// …and whether adopting `node` does anything: it has a parent to leave, or is another document's.
function needsAdopting(parent, node) {
  return parentNodeOf(node) != null || nodeDocumentOf(node) !== destinationDocument(parent);
}

// The engine's documents' objects (documents.rs `inert_template_document`).
hostSteps.newDocument = () => newHTMLDocument();

// The registry association `registry` given to `root` and each node of its tree under it (elements only where
// `elementsOnly`) whose association is one `match` names, a bit per association (`REGISTRY_UNSET`: none set,
// `REGISTRY_TRACKING`: the template contents' null) — the engine's walk (ce_reactions.rs `ceRestamp`).
const REGISTRY_UNSET = 1 << UNSET_REGISTRY, REGISTRY_TRACKING = 1 << TRACKING_REGISTRY;
function restampRegistries(root, match, registry, elementsOnly) {
  dom.ceRestamp(nidOf(root), match, registryCodeOf(registry), registry ?? null, elementsOnly);
}
// DOM §4.2.3's mutation algorithms — "insert", "remove", "replace", "replace all" — are one change of a parent's
// children, the engine's (mutation.rs `change_children`): the children `removing` names taken out — one (remove,
// replace), every one (`ALL_CHILDREN`: replace all) or none (null: insert) — and `nodes` (out of any fragment already:
// `nodesOf`) inserted before `child` (null: last), in the order the algorithms write them, the bindings' steps in its
// course called back where they fall (`CHANGE_STEPS`), and those it ends with taken as it returns (`changeFinished`).
// Each node is adopted into the parent's document first — a replacement's before the child is removed (DOM "replace"
// step 6, before 7); replace all's after the children are (its insertion's step 6.1), the engine's to call for. `parsed`
// — what a markup setter's fragment parse made — has its custom elements' upgrades enqueued before anything else, as its
// parse's "create an element" enqueued them: they run ahead of the removed children's disconnections. The removed nodes;
// a NotFoundError where the child to remove is none of the parent's; and the insertion's refusal where the removals' own
// steps left it invalid (a frame's discarding; the removals standing).
const ALL_CHILDREN = 'all';
function changeChildren(parent, removing, nodes, child, parsed = false) {
  if (parsed) {
    for (let i = 0; i < nodes.length; i++) ceEnqueueUpgradesIn(nodes[i]);
  }
  const all = removing === ALL_CHILDREN;
  if (!all) adoptAllIntoParent(parent, nodes);
  const answer = changeChildrenOf(parent, removing === null ? -1 : all ? -2 : nidOf(removing), nodes,
    child === null ? -1 : nidOf(child), all && listSome(nodes, (n) => needsAdopting(parent, n)), CHANGE_STEPS);
  if (answer === REMOVED_NOT_A_CHILD) {
    throw new DOMException('The node to be removed is not a child of this node.', 'NotFoundError');
  }
  const flags = dom.changeFlags[0];
  const removed = answer ?? NO_NODES, added = (flags & CHANGE_REFUSED) !== 0 ? NO_NODES : nodes;
  if (removed.length !== 0 || added.length !== 0) changeFinished(parent, added, removed, flags, all);
  if ((flags & CHANGE_REFUSED) !== 0) {
    throw (flags & CHANGE_MISPLACED) !== 0
      ? new DOMException('The new child can no longer be inserted into this node.', 'HierarchyRequestError')
      : new DOMException('The node before which the new node is to be inserted is not a child of this node.', 'NotFoundError');
  }
  return removed;
}
function adoptAllIntoParent(parent, nodes) {
  for (let i = 0; i < nodes.length; i++) adoptIntoParent(parent, nodes[i]);
}
// The bindings' steps in the course of a change of children, by the index the engine calls them by (mutation.rs
// `STEP_*`) — each only where it has something to do.
// (…and the hooks of the realm whose document the frames it removed left: `removedFramesSettled`)
let framesLeft = null;
export const CHANGE_STEPS = [
  adoptAllIntoParent,
  shadowHostJoined,
  // (…a removed subtree's frames, their browsing contexts discarded)
  (frames) => {
    // (…none of a tree in no document, whose frames have none)
    if (frameRealmOf(frames[0]) !== null || frameNavHas(frames[0], FN_LOAD_FIRED)) {
      framesLeft = hooksOf(realmGlobalOf(hostNamespace.contextOf(frames[0]))) ?? realmHooks;
    }
    for (let i = 0; i < frames.length; i++) discardBrowsingContext(frames[i]);
  },
  // (…the select a removal asked for a reset, the options it changed, and how its `<selectedcontent>` follows: at a
  // microtask — it shows the removed option's content until then, selectedcontent-insertion-removal)
  selectAnswered,
  runSourceInsertionStep
];
// What a change of children ends with, the record made: what the engine's own steps did that the bindings hear of (a
// slot signaled, an observer given a transient registration, an element's state changed, the observations and the
// cascade a change asks for), the removed subtrees disconnected — or, out of no connected tree, a form-associated
// custom element's form state reconciled — and the inserted ones' insertion steps, an option's among them, an outer
// <script>'s children changed steps, and their connection steps. A `<select>` rebuilt
// wholesale (`select.innerHTML = …`, a Stimulus / jQuery refresh) initialises and reconciles its options, the implicit
// default landing even on a detached or multiple one; any other insertion asks for a reset once over the batch — the
// last inserted selected option wins, not the first. The load a frame it took out was the last to delay goes ahead at its
// end, what it inserted in place, but before a script that is runs (Chrome and Firefox alike: `el.innerHTML = '<b>n</b>'`,
// `frame.replaceWith(script)`).
function changeFinished(parent, added, removed, flags, all, addedLater = null) {
  const connected = (flags & CHANGE_CONNECTED) !== 0;
  engineWritten();
  if (connected) for (let i = 0; i < removed.length; i++) fireCEDisconnect(removed[i]);
  else for (let i = 0; i < removed.length; i++) resetFormStateIn(removed[i]);
  if (formNamingCustoms) idsChanged(parent);
  // (…a `<picture>`'s `<source>` or `<img>` inserted or removed)
  if ((flags & CHANGE_PICTURE_SOURCES) !== 0) updatePictureImages();
  if (added.length !== 0) finishInsertion(parent, added, connected, flags, all, addedLater);
  legendsChanged(parent, removed);
  legendsChanged(parent, added);
  removedFramesSettled();
}
// A fieldset's `<legend>` gone or come: its first may be another, whose controls it disables no more.
function legendsChanged(parent, children) {
  if (!hasFormAssociatedCustomElements() || !isHtml(parent, 'fieldset')) return;
  for (let i = 0; i < children.length; i++) {
    if (isHtml(children[i], 'legend')) return resetDisabledStatesFrom(parent);
  }
}
// …and what the insertion of `child`, which the parser put where a `<template for>` patches, asks of what it is in — closed
// by the parser before that (html_parse.rs `BUILT_PATCHED`): an option's select to show its selection, an image to choose
// again, a fieldset its legend.
export function childPatched(child) {
  const parent = parentNodeOf(child);
  if (parent === null) return;
  if (isHtml(child, 'option')) optionsChanged([child]);
  updatePictureImages();
  legendsChanged(parent, [child]);
}
export function removedFramesSettled() {
  if (framesLeft === null) return;
  const hooks = framesLeft;
  framesLeft = null;
  hooks.framesLetGo();
}
function finishInsertion(parent, added, connected, flags, all, addedLater) {
  insertionSteps(added);
  if (all && isHtml(parent, 'select')) finalizeSelectOptions(parent, FINALIZE_INSERTED);
  else if ((flags & CHANGE_ASKS_RESET) !== 0) askForReset(parent, added);
  if (isScriptElement(parent)) realmHooks.prepareScript(parent);
  if (connected) realmHooks.fireCEConnect(added, addedLater);
  else for (let i = 0; i < added.length; i++) resetFormStateIn(added[i]);
}
// The changes of children one of the engine's own algorithms made (mutation.rs `changes_value`) finished, in order —
// `made[at]` their count, each `[parent, added, removed, flags]` after it — and what else it wrote taken; the index
// past them. (…a load a frame they removed was the last to delay fired as the task that queued: a range's removal Chrome
// fires it after, Firefox in the course of)
export function finishChanges(made, at) {
  framesLeft = null;
  const end = at + 1 + 4 * made[at];
  // (…an element inserted before what a later one of them put in it connects without that, which its own insertion connects:
  // whether `el`, beneath `root`, is of one after the change now finished)
  let last = null, i = at + 1;
  const addedLater = (el, root) => {
    if (last === null) {
      last = new InternalMap();
      for (let k = at + 1; k < end; k += 4) for (let j = 0, added = made[k + 1]; j < added.length; j++) last.set(added[j], k);
    }
    for (let n = el; n !== root && n !== null; n = parentOrHostOf(n)) if (last.get(n) > i) return true;
    return false;
  };
  for (; i < end; i += 4) changeFinished(made[i], made[i + 1], made[i + 2], made[i + 3], false, addedLater);
  engineWritten();
  return end;
}
// The selection's anchor and focus as the engine's edits take them — its range's ends, a shadow tree's as they are,
// ordered by its direction — or none where it has no range. `doc`'s, a document of this realm (selection.js
// `selectionIn`), where one is named.
function selectionEnds(doc) {
  const r = realmHooks.selectionRange(doc);
  if (!r) return null;
  const startPoint = rangeStart(r), startNode = startPoint[0], startOffset = startPoint[1];
  const endPoint = rangeEnd(r), endNode = endPoint[0], endOffset = endPoint[1];
  const start = boundaryNid(startNode), end = boundaryNid(endNode);
  return realmHooks.selectionBackward(doc) ? [end, endOffset, start, startOffset] : [start, startOffset, end, endOffset];
}
// Backspace / Delete in the editing host the selection is in (editing_delete.rs `editDelete`): its range, or a step from
// its caret — a character's or a word's, back or `forward` — deleted, what that changed finished, and the caret where
// the engine says. Whether it has an `input`: a step that changes nothing has none, a selection's deletion one all the
// same (Chrome, Firefox).
export function deleteInEditingHost(forward, word, doc = globalThis.document) {
  const ends = selectionEnds(doc);
  if (!ends) return false;
  feedSheetsOf(doc);
  const ranged = ends[0] !== ends[2] || ends[1] !== ends[3];
  const made = dom.editDelete(ends[0], ends[1], ends[2], ends[3], forward, word, CHANGE_STEPS);
  if (made === undefined) return ranged;
  finishHostEdit(doc, made);
  return ranged || made[0];
}
// What an insertion in an editing host inserts (editing_insert.rs `editInsert`): text, a line break, a paragraph's break.
export { EDIT_TEXT, EDIT_LINE_BREAK, EDIT_PARAGRAPH };
// Typing, Enter and Shift+Enter in the editing host the selection is in, and execCommand's insertions
// (editing_insert.rs `editInsert`): the selection's contents deleted, `text` (`EDIT_TEXT`: its lines, a paragraph's
// break between them — nothing at all for none), a line break or a paragraph's break inserted at the caret, the cloning
// steps of the elements a split copied run, what that changed finished, and the caret where the engine says. Whether
// anything was inserted.
export function insertInEditingHost(kind, text = '', doc = globalThis.document) {
  const ends = selectionEnds(doc);
  if (!ends) return false;
  feedSheetsOf(doc);
  const made = dom.editInsert(ends[0], ends[1], ends[2], ends[3], kind, text, CHANGE_STEPS);
  if (made === undefined) return false;
  finishHostEdit(doc, made);
  return true;
}
// The nodes inserting `node` inserts: a fragment's children — taken out of it, a change of its children with a record of
// its own (DOM "insert" step 3) — or itself; none for null.
function nodesOf(node) {
  if (node === null) return NO_NODES;
  if (nodeTypeOf(node) !== NODE_FRAGMENT) return [node];
  return changeChildren(node, ALL_CHILDREN, NO_NODES, null);
}
const NO_NODES = [];

// WebIDL: appendChild/insertBefore/replaceChild take non-nullable Node
// arguments, so a non-Node (null, undefined, a plain object) is a TypeError
// *before* the algorithm runs. Realm-safe: a duck-typed numeric nodeType is
// enough (avoids cross-document `instanceof` pitfalls).
function assertNodeArg(value) {
  if (value == null || typeof nodeTypeOf(value) !== 'number') {
    throw new TypeError("Argument is not an object that implements Node");
  }
}

// HTML "to get the list of options" for a `<select>` — the engine's (validity.rs `list_of_options`): its option
// descendants in tree order past transparent wrappers (a customizable select's `<div>`) and one level of `<optgroup>`,
// none under an `<hr>`, a `<datalist>`, a nested `<optgroup>` or a nested `<select>`.
export function listOfOptions(select) {
  return dom.listOfOptions(nidOf(select));
}

// open-ui customizable combobox filtering (tentative): the input's value set fires a cancelable `beforefilter` at it,
// and unless that is canceled — the page keeping the filtering it had — its list's options are filtered by the value
// (combobox.rs `filter_combobox`: `:filtered`, which the UA sheet hides).
export function runComboboxFilter(input) {
  const list = dom.comboboxList(nidOf(input));
  if (list === null) return;
  const ev = new Event('beforefilter', { __proto__: null, bubbles: false, cancelable: true });
  dispatchEvent(input, ev);
  if (!eventState(ev).canceled) dom.filterCombobox(nidOf(input), nidOf(list));
}

// ── DOMTokenList ─────────────────────────────────────────────────
// https://dom.spec.whatwg.org/#interface-domtokenlist — the live token
// list behind classList / relList / sandbox / etc. Backed by (element,
// attribute local name): the engine reads the token set from the arena's
// attribute and answers what an edit writes (token_list.rs); the write
// round-trips through setAttribute so MutationObserver / cascade / CE
// callbacks see it.

// DOMTokenList (DOM §7.1): its binding generated from its IDL (generated/bindings.js); what each member does, here —
// over the element's attribute, whose token set the engine keeps (token_list.rs). Its state, in its slots: the element
// and the attribute's name.
const tokenListImpl = {
  init(list, el, attr) {
    list.el   = el;
    list.attr = attr;
  },
  get_length(list) { return dom.tokenListLength(nidOf(list.el), list.attr); },
  item(list, index) { return dom.tokenListItem(nidOf(list.el), list.attr, index); },
  contains(list, token) { return dom.tokenListContains(nidOf(list.el), list.attr, token); },
  add(list, tokens) { tokenListEdit(list, TOKEN_ADD, tokens, undefined, 'add'); },
  remove(list, tokens) { tokenListEdit(list, TOKEN_REMOVE, tokens, undefined, 'remove'); },
  toggle: (list, token, force) => tokenListEdit(list, TOKEN_TOGGLE, [token], force, 'toggle'),
  replace: (list, token, newToken) => tokenListEdit(list, TOKEN_REPLACE, [token, newToken], undefined, 'replace'),
  // Per spec, supports(token) throws only when the associated attribute
  // defines no supported tokens (e.g. class); for rel / sandbox it returns
  // whether the ASCII-lowercased token is in the supported set — the engine's
  // (token_list.rs `supported_tokens`).
  supports(list, token) {
    const supported = dom.tokenListSupports(nidOf(list.el), list.attr, token);
    if (supported === undefined) {
      throw new TypeError("Failed to execute 'supports' on 'DOMTokenList': DOMTokenList has no supported tokens.");
    }
    return supported;
  },
  get_value(list) { return attrsOf(list.el)[list.attr] || ''; },
  set_value(list, v) { setAttributeNS(list.el, null, list.attr, v); }
};
// An edit of the set (`TOKEN_ADD` …) by `method`: the update steps' write, where they write, and the method's result —
// or the exception of a token the engine refuses (token_list.rs `refusal`: an empty one, else one with ASCII whitespace;
// `replace`'s both for emptiness first, so `replace(" ", "")` is a SyntaxError).
function tokenListEdit(list, op, tokens, force, method) {
  // (…two answers, or four with a refusal: each read by index in bounds, none through `Array.prototype`)
  const parts = dom.tokenListEdit(nidOf(list.el), list.attr, op, tokens, force);
  const result = listAt(parts, 0), value = listAt(parts, 1), refused = listAt(parts, 2), index = listAt(parts, 3);
  if (refused !== undefined) {
    const prefix = `Failed to execute '${method}' on 'DOMTokenList': `;
    if (refused === EMPTY_TOKEN) throw new DOMException(prefix + 'The token provided must not be empty.', 'SyntaxError');
    const spaced = method === 'replace' ? 'The token provided contains HTML space characters.'
      : `The token provided ('${tokens[index]}') contains HTML space characters, which are not valid in tokens.`;
    throw new DOMException(prefix + spaced, 'InvalidCharacterError');
  }
  if (value !== undefined) setAttributeNS(list.el, null, list.attr, value);   // (…the attribute in no namespace)
  return result;
}
const DOMTokenListBinding = defineDOMTokenList(tokenListImpl);

// The getter of an element's token list for the attribute `attr`: one per (element, attribute).
export function tokenListOf(attr) {
  return sameObject('tokenList:' + attr, (el) => DOMTokenListBinding.create(el, attr));
}
// …and the tokens of a DOMTokenList of any realm — undefined for anything else.
const TOKEN_LIST_KEY = brandKey('DOMTokenList');
export function tokensOf(v) {
  const list = slotsOf(v, TOKEN_LIST_KEY);
  return list && listBuild((add) => {
    for (let i = 0, n = tokenListImpl.get_length(list); i < n; i++) add(tokenListImpl.item(list, i));
  });
}

// ── Namespaces + createElementNS validation ────────────
// HTML_NS / SVG_NS imported from constants.js (shared with form-helpers /
// dom-class-aliases); the XML / XMLNS namespaces are local to this module.

// SVGAnimatedString (SVG 2 §4.6.7), generated from its IDL: an attribute reflected as a base value and an animated one
// — what an animation element has it show (smil.rs), else the base value. Made by the platform alone, one per element and member
// (`svgAnimatedStringOf`). One that also reflects a deprecated XLink attribute (SVGURIReference's `href`, `xlink:href`)
// reads and writes that one where it is present and the plain one is not; but while an animation gives the element the
// plain one, it is that one that is read, '', and written (Chrome and Firefox).
const svgShownVal = (s, name) => domOf(s.el)?.smilShown(s.el, name) ?? null;
const deprecatedOf = (s) => (s.xlink && getAttributeNS(s.el, null, s.attr) === null && getAttributeNS(s.el, XLINK_NS, s.attr) !== null && svgShownVal(s, s.attr) === null);
const svgBaseVal = (s) => getAttributeNS(s.el, deprecatedOf(s) ? XLINK_NS : null, s.attr) ?? '';
const svgAnimVal = (s) => svgShownVal(s, s.attr) ?? (s.xlink && getAttributeNS(s.el, null, s.attr) === null ? svgShownVal(s, 'xlink:' + s.attr) : null) ?? svgBaseVal(s);
const svgAnimatedString = defineSVGAnimatedString({
  init(s, el, attr, xlink) { s.el = el; s.attr = attr; s.xlink = xlink; },
  get_baseVal: svgBaseVal,
  set_baseVal(s, v) {
    // (…a `<script>`'s `href` a Trusted Types sink)
    const value = localNameOf(s.el) === 'script' && s.attr === 'href' ? trustedScriptURL(s.el, v, 'SVGScriptElement href') : trustedText(v);
    if (deprecatedOf(s)) setAttributeNS(s.el, XLINK_NS, 'xlink:' + s.attr, value);
    else setAttributeNS(s.el, null, s.attr, value);
  },
  get_animVal: svgAnimVal
});
// …the getter of an element's for the member `member`, reflecting `attr` (and its XLink one, with `xlink`).
export const svgAnimatedStringOf = (member, attr, xlink = false) => sameObject(member, (el) => svgAnimatedString.create(el, attr, xlink));

// DOMStringMap (HTML §3.2.6.6), generated from its IDL: an element's `dataset` (`newDataset`), a legacy platform object
// of named properties ([LegacyOverrideBuiltIns]) whose slots hold its element — its NULL-namespace `data-*` attributes,
// read through on every access: `dataset.fooBar` ↔ `data-foo-bar`. The name conversions — a hyphen folded only before
// an ASCII lower alpha, `data-a-1` ↔ `a-1` — and which names are supported — those that round-trip, a `data-Foo` none,
// `dataset['-foo']` reading nothing though `data--foo` is there (it is `Foo`'s) — are the engine's (attributes.rs
// `datasetAttr`: a property name's attribute, or null for none; `datasetNames`). (…made by the platform alone: the
// interface has no constructor)
const datasetElementOf = (map) => slotsOf(map, 'DOMStringMap').element;
const DOMStringMap = defineDOMStringMap({
  namedGetter(map, name) {
    const attr = dom.datasetAttr(name);
    return attr === null ? null : getAttributeNS(datasetElementOf(map), null, attr);
  },
  supportedNames: (map) => dom.datasetNames(datasetElementOf(map)),
  // (…a name with U+002D before an ASCII lower alpha, which the camelCase→`data-*` conversion would make another's: a
  // SyntaxError; a name no attribute may have — an embedded space — InvalidCharacterError, the attribute's to say. The
  // NULL-namespace attribute it writes and removes, a same-named one of another namespace left alone.)
  namedSetter(map, name, value) {
    const attr = dom.datasetAttr(name);
    if (attr === null) {
      throw new DOMException(`Failed to set a named property '${name}' on 'DOMStringMap': '${name}' is not a valid property name.`, 'SyntaxError');
    }
    setAttrValueNullNS(datasetElementOf(map), attr, value);
  },
  namedDeleter(map, name) {
    removeAttributeNS(datasetElementOf(map), null, dom.datasetAttr(name));
  }
});

// DOM's names (§1.5), the engine's (namespaces.rs): a valid element local name, attribute local name, doctype name.
const isValidElementLocalName = (name) => dom.validName(0, name);
const isValidAttributeLocalName = (name) => dom.validName(1, name);
const isValidDoctypeName = (name) => dom.validName(2, name);

// The node a namespace lookup starts from in the engine (namespaces.rs): an Attr's element, any other node itself.
function namespaceLookupNid(node) {
  const n = nodeTypeOf(node) === NODE_ATTRIBUTE ? attrOwnerOf(node) : node;
  return n ? nidOf(n) : null;
}

// https://dom.spec.whatwg.org/#dom-document-createevent — the legacy
// createEvent table: ASCII-lowercased interface name → the event interface's
// global constructor name. Anything not here is a NotSupportedError.
const CREATE_EVENT_INTERFACES = {
  __proto__: null,
  beforeunloadevent:      BeforeUnloadEvent,
  compositionevent:       CompositionEvent,
  customevent:            CustomEvent,
  devicemotionevent:      DeviceMotionEvent,
  deviceorientationevent: DeviceOrientationEvent,
  dragevent:              DragEvent,
  event:                  Event,
  events:                 Event,
  focusevent:             FocusEvent,
  hashchangeevent:        HashChangeEvent,
  htmlevents:             Event,
  keyboardevent:          KeyboardEvent,
  messageevent:           MessageEvent,
  mouseevent:             MouseEvent,
  mouseevents:            MouseEvent,
  storageevent:           StorageEvent,
  svgevents:              Event,
  textevent:              TextEvent,
  // (…but touchevent, which the Touch Events spec adds only where it exposes its legacy APIs — no touch screen here,
  // no `ontouchstart`, as on a desktop Chrome; and wheelevent, a non-legacy interface: both NotSupportedError)
  uievent:                UIEvent,
  uievents:               UIEvent
};
// …the uninitialized event of the one `legacyName` names: the interface itself, not a global a page may have replaced;
// TextEvent's and BeforeUnloadEvent's, which have no constructor, their own.
function legacyEvent(legacyName) {
  const Interface = CREATE_EVENT_INTERFACES[legacyName];
  const ev = Interface === TextEvent ? createTextEvent() : Interface === BeforeUnloadEvent ? createBeforeUnloadEvent() : new Interface('');
  eventState(ev).initialized = false;
  return ev;
}

// An element's attribute list (DOM §4.9) is the engine's (attributes.rs): an attribute found by its qualified name — an
// HTML element's in an HTML document ASCII-lowercased — or by its namespace and local name, as the key the arena stores
// it under (its attribute store's key: its qualified name, or that name numbered where two share it); and every change of it made
// there with "handle attribute changes" — the record queued, the reaction enqueued, an input's type change — what is
// left of the attribute change steps the bindings' (`attributeChangeSteps`), by the steps the change answers.
const ATTR_SET_BY_PAGE = ATTR_SET | ATTR_BY_PAGE, ATTR_SET_NS_BY_PAGE = ATTR_SET_NS | ATTR_BY_PAGE;
const attrKeyNS = (el, namespace, localName) => dom.attrKey(el, BY_NS, namespace, localName);
// The change `how` makes of `el`'s attributes, made: `[steps, key, oldValue, localName]`, or null where it made none (a
// removal of an attribute it has not). A name refused throws.
function changeAttribute(el, how, a, b, c, d) {
  const made = dom.attrWrite(el, how, a, b, c, d);
  if (made === undefined) return null;
  if (typeof made !== 'number') return made;
  if (made === TRUST_ASKED) {
    return how === ATTR_SET_BY_PAGE
      ? changeAttribute(el, ATTR_SET, a, trustedAttribute(el, null, a, b, false))
      : changeAttribute(el, ATTR_SET_NS, a, b, trustedAttribute(el, a, b, c, true));
  }
  if (made === INVALID_ATTRIBUTE_NAME) throw new DOMException("'" + a + "' is not a valid attribute name.", 'InvalidCharacterError');
  throw new DOMException(EXTRACT_ERRORS[made][0], EXTRACT_ERRORS[made][1]);
}
// …and with the bindings' share of handling it run.
function writeAttribute(el, how, a, b, c, d) {
  const made = changeAttribute(el, how, a, b, c, d);
  if (made !== null) attributeChanged(el, made);
}

// DOM "validate and extract" — the engine's (namespaces.rs `validate_and_extract`): `qualifiedName`'s namespace, prefix
// and local name in `namespace`, for an element or, with `context` 'attribute', an attribute; else the DOMException
// saying why not.
const EXTRACT_ERRORS = [
  null,
  ['The qualified name contains an invalid prefix.', 'InvalidCharacterError'],
  ['The local name is not a valid name.', 'InvalidCharacterError'],
  ['A namespace prefix was given but no namespace.', 'NamespaceError'],
  ['The "xml" prefix requires the XML namespace.', 'NamespaceError'],
  ['The "xmlns" name requires the XMLNS namespace.', 'NamespaceError'],
  ['The XMLNS namespace is reserved for the xmlns name.', 'NamespaceError']
];
function validateAndExtract(namespace, qualifiedName, context) {
  const answer = dom.validateAndExtract(namespace, qualifiedName, context === 'attribute');
  if (typeof answer === 'number') throw new DOMException(EXTRACT_ERRORS[answer][0], EXTRACT_ERRORS[answer][1]);
  return { namespace: answer[0], prefix: answer[1], localName: answer[2] };
}

// ChildNode (DOM §4.2.8) and NonDocumentTypeChildNode's members, for the node they are called on: CharacterData's
// (generated) and Element's and DocumentType's. `nodes` are nodes or strings, a string a Text node to be.
function childNodeBefore(child, nodes) {
  const parent = parentOrHostOf(child);
  if (!parent) return;
  // viable previous sibling: first preceding sibling not itself being inserted.
  let ref = previousSiblingOf(child);
  while (ref && listIndexOf(nodes, ref) !== -1) ref = previousSiblingOf(ref);
  const node = convertNodesIntoNode(nodes, child);
  insertBefore(parent, node, ref ? nextSiblingOf(ref) : relativeOf(parent, RELATIVE_FIRST_CHILD));
}
function childNodeAfter(child, nodes) {
  const parent = parentOrHostOf(child);
  if (!parent) return;
  // viable next sibling: first following sibling not itself being inserted.
  let ref = nextSiblingOf(child);
  while (ref && listIndexOf(nodes, ref) !== -1) ref = nextSiblingOf(ref);
  insertBefore(parent, convertNodesIntoNode(nodes, child), ref);
}
function childNodeReplaceWith(child, nodes) {
  const parent = parentOrHostOf(child);
  if (!parent) return;
  let ref = nextSiblingOf(child);
  while (ref && listIndexOf(nodes, ref) !== -1) ref = nextSiblingOf(ref);
  const node = convertNodesIntoNode(nodes, child);
  // Replace the child with the node (DOM "replace": the child removed, then the node — a fragment's children —
  // inserted, one record). If it was detached while converting (a node arg adopted it), fall back to the viable next
  // sibling.
  if (parentOrHostOf(child) === parent) replaceChild(parent, node, child);
  else insertBefore(parent, node, ref);
}
export function childNodeRemove(child) {
  const parent = parentNodeOf(child);
  if (parent) removeChild(parent, child);
}
// …the element siblings before and after it (a text or comment sibling skipped): the engine's to name.
const previousElementSiblingOf = (child) => relativeOf(child, RELATIVE_PREVIOUS_ELEMENT);
const nextElementSiblingOf = (child) => relativeOf(child, RELATIVE_NEXT_ELEMENT);

// ParentNode (DOM §4.2.6)'s members, for the parent they are called on: DocumentFragment's (generated), Element's and
// Document's. `nodes` are nodes or strings, a string a Text node to be.
function parentNodePrepend(parent, nodes) {
  insertBefore(parent, convertNodesIntoNode(nodes, parent), childAtOf(parent, 0));
}
function parentNodeAppend(parent, nodes) {
  appendChild(parent, convertNodesIntoNode(nodes, parent));
}
// …"replace all": 1. convert nodes (moving any from their old parents, which fires removal records THERE); 2. validate
// the result against the parent (a Document with an existing element child rejects another element, etc.) BEFORE
// touching its children; 3. detach its current children and insert the new ones, queueing a SINGLE childList record
// (removed = all old, added = all new) — not one per child.
function parentNodeReplaceChildren(parent, nodes) {
  const node = convertNodesIntoNode(nodes, parent);
  dom.checkInsertion(node, parent, null, false);
  replaceAllChildren(parent, node);
}
// …its children that are elements, a LIVE HTMLCollection (`item` / `namedItem`, the named getter): one per parent, so
// `el.children === el.children` and a hot traversal reads it in O(1); its Proxy re-runs the filter once an edge of the
// tree has changed (`currentEdgeGen`), and not for an attribute written to each child in turn.
const childrenOf = sameObject('children', (parent) => liveHTMLCollection(() => childElementsOf(parent), currentEdgeGen));
// …and the first, the last, and how many — the engine's to name, rather than `children`'s, so a hot traversal
// allocates no array to read one.
const firstElementChildOf = (parent) => relativeOf(parent, RELATIVE_FIRST_ELEMENT);
const lastElementChildOf = (parent) => relativeOf(parent, RELATIVE_LAST_ELEMENT);
const childElementCountOf = (parent) => childCountOf(parent, true);

// A Node is an EventTarget (DOM §4.4), but its object is the engine's: made by `__dom.NodeBase` (node_handle.rs), a
// wrapper of a handle on V8's C++ heap that frees the node's slot when V8 collects it — for the class being constructed,
// so it is allocated once, reading `new.target.prototype` once (custom-elements/HTMLElement-constructor).
// Its type is given by the class constructing it (`nodeObject(new.target, NODE_TEXT)`) and fixed, its identity's
// (node-identity.js): `nodeType` is Node.prototype's read-only accessor over it, so the type its members' brand checks
// read is the one it was made with (`x.nodeType = 1` had made a text node no CharacterData).
// A node's object, of its interface's `newTarget`: what the constructors of the node interfaces make it by, no `super`, so nothing
// of a page's put in their [[Prototype]] chains is called (webidl.js `createObject`).
function nodeObject(newTarget, type, ...none) {
  return stampNode(reflectConstruct(dom.NodeBase, none, newTarget), type);
}
// …an element's or an Attr's, with its name.
function namedNodeObject(newTarget, type, ns, prefix, localName, tag, ...none) {
  return stampNamedNode(reflectConstruct(dom.NodeBase, none, newTarget), type, ns, prefix, localName, tag);
}
// A node's own steps, which its members and the driver's code call alike: functions of the node — by its type where the
// kinds answer apart — and no member of a prototype's, which a page would see and could replace.
// Its node value (DOM): an Attr's value, character data's data, null for the rest, whose setter does nothing.
export function nodeValueOf(node) {
  switch (nodeTypeOf(node)) {
    case NODE_ATTRIBUTE: return attrValueOf(node);
    case NODE_TEXT: case NODE_CDATA: case NODE_COMMENT: case NODE_PI: return dataOf(node);
    default: return null;
  }
}
// (…nullable: both null and undefined the empty string)
function setNodeValue(node, value) {
  switch (nodeTypeOf(node)) {
    case NODE_ATTRIBUTE: setAttrValue(node, value); break;
    case NODE_TEXT: case NODE_CDATA: case NODE_COMMENT: case NODE_PI: setData(node, value == null ? '' : String(value)); break;
  }
}
// (…what a page writes to `node`, an attribute's a Trusted Types sink where it is one)
const writtenTo = (node, value) => (nodeTypeOf(node) === NODE_ATTRIBUTE ? trustedAttributeNode(attrOwnerOf(node), node, value) : value);
// Its text content (DOM): its descendant text content — its Text descendants' data, CDATA sections' too, in tree order —
// character data's own data, null for a document or a doctype: the engine's (traversal.rs `text_content`), but an Attr's,
// its value, which the bindings hold.
export function textContentOf(node) {
  const text = dom.textContent(node);
  return text === false ? attrValueOf(node) : text;
}
// HTML "set the inner text": the element's children replaced by the value's rendered text fragment (text_setters.rs).
export function setInnerText(el, value) {
  const made = dom.setInnerText(nidOf(el), value, CHANGE_STEPS);
  if (made !== undefined) finishChanges(made, 1);
}
// …and its setting: an element's or a fragment's children replaced by one Text node — DOM "string replace all", none for
// the empty string: one childList record (PM/Tiptap's domchange observer reads it), the removed subtree's removing steps
// and disconnections — character data's data and an Attr's value set, nothing for a document or a doctype.
export function setTextContent(node, value) {
  const text = String(value == null ? '' : value);
  switch (nodeTypeOf(node)) {
    case NODE_ELEMENT: case NODE_FRAGMENT:
      // (…made in this node's document, which adopts nothing then — and not through `createTextNode`, which a page may
      // have replaced)
      replaceAllChildren(node, text.length > 0 ? nodeMadeFor(nodeDocumentOf(node), NODE_TEXT, text, node) : null);
      break;
    case NODE_ATTRIBUTE: setAttrValue(node, text); break;
    case NODE_TEXT: case NODE_CDATA: case NODE_COMMENT: case NODE_PI: setData(node, text); break;
  }
}
// `Node.baseURI`: its node document's document base URL — a document's its own, honouring its first `<base href>` (else
// its URL) — the realm's URL where it has none.
export function baseURIOf(node) {
  if (nodeTypeOf(node) === NODE_DOC) return documentBaseURL(node);
  const doc = nodeDocumentOf(node);
  return doc ? documentBaseURL(doc) : realmURL() || 'about:blank';
}
// `Node.contains(other)`: whether `other` is an inclusive descendant (DOM §4.2.1) of `node` — its tree's, not a shadow
// tree's under it, which no `contains` crosses (Chrome: `host.contains(nodeInItsShadow)` is false): the engine's answer
// (a fast call) — an Attr, in no tree, only itself, and no node none.
// (jQuery 3.x's `isAttached(elem)` is `jQuery.contains(elem.ownerDocument, elem)`, `document.contains(elem)`.)
export function nodeContains(node, other) {
  if (node == null || other == null) return false;
  if (other === node) return true;
  return dom.contains(nidOf(node), nidOf(other));
}
// DOM "get the root", the engine's: its tree's root (a shadow root the root of its own), or with `composed` its
// shadow-including root — an Attr, in no tree, its own.
function rootNodeOf(node, options) {
  return relativeOf(node, options && options.composed ? RELATIVE_SHADOW_INCLUDING_ROOT : RELATIVE_ROOT) ?? node;
}
// `Node.isEqualNode(other)` per DOM spec — structural equality
// ignoring node identity. Turbo Drive's `PageRenderer.
// mergeProvisionalElements` walks the old/new head's provisional
// elements and calls `newElement.isEqualNode(element)` to decide
// which to keep; without this the render chain throws "isEqualNode
// is not a function" inside `await prepareToRenderSnapshot`,
// never fires `turbo:before-render`, and the body swap that should
// turn `/edit` into the `/show` page silently aborts (the URL
// updates via history.pushState earlier in the chain but the DOM
// stays on the edit form).
function isEqualNode(node, other) {
  if (other == null || nodeTypeOf(node) !== nodeTypeOf(other)) return false;
  // (…an Attr by its namespace, local name and value; any other node the engine's — traversal.rs `is_equal_node`)
  if (nodeTypeOf(node) === NODE_ATTRIBUTE) {
    return namespaceOf(node) === namespaceOf(other) && localNameOf(node) === localNameOf(other) && attrValueOf(node) === attrValueOf(other);
  }
  return dom.isEqualNode(nidOf(node), nidOf(other));
}
// Where `other` is against this node in tree order (DOM §4.4), the engine's (traversal.rs): an Attr goes as its
// element and its place in that element's attribute list. (Sizzle / Stimulus sort by it; idiomorph reads its
// CONTAINS / CONTAINED_BY bits.)
function compareDocumentPosition(node, other) {
  if (other === node) return 0;
  return dom.comparePosition(
    positionNode(other),
    positionAttrKey(other),
    boundaryNid(other),
    positionNode(node),
    positionAttrKey(node),
    boundaryNid(node)
  );
}
// Shallow / deep node cloning. jQuery probes feature support
// via `document.createElement('div').cloneNode(true).attachEvent`
// etc. before initialising, so this needs to work even on
// detached nodes. Cloned nodes copy attrs and (deep) clone
// children; listeners + custom-element state are intentionally
// *not* copied (matches HTML spec).
function cloneNode(node, deep) {
  // DOM: cloning a shadow root directly is not allowed (a shadow root is
  // cloned only as part of cloning its clonable host) — throw NotSupportedError.
  if (isShadowRoot(node)) {
    throw new DOMException("Failed to execute 'cloneNode' on 'Node': ShadowRoot nodes are not clonable.", 'NotSupportedError');
  }
  // (…made by the node's own realm, whose objects the copies are: `makingRealmOf`)
  const realm = makingRealmOf(node);
  if (realm !== null) return inRealm(realm, 'cloneNode', node, deep);
  // (…an attribute, no tree's: the bindings')
  if (nodeTypeOf(node) === NODE_ATTRIBUTE) return attributeNode(localNameOf(node), namespaceOf(node), prefixOf(node), attrValueOf(node), nodeDocumentOf(node));
  const made = engineClone(node, deep);
  upgradeCopies(made, 1);
  return made[0];
}
// `Node.normalize()` per DOM spec — merge adjacent exclusive-Text
// children (concatenating their data), drop empty Text nodes, then
// recurse into element children. Sanitizers / contenteditable
// reconcilers call it to coalesce text runs after repeated edits.
// (…the engine's whole: character_data.rs `normalize`)
function normalizeNode(node) {
  finishChanges(dom.normalize(node, CHANGE_STEPS), 0);
}
// https://dom.spec.whatwg.org/#dom-node-lookupnamespaceuri
// Namespace lookups (DOM §4.4) are the engine's (namespaces.rs).
function nodeLookupNamespaceURI(node, prefix) {
  return dom.locateNamespace(namespaceLookupNid(node), (prefix == null || prefix === '') ? null : String(prefix));
}
// https://dom.spec.whatwg.org/#dom-node-isdefaultnamespace
function nodeIsDefaultNamespace(node, namespace) {
  const want = (namespace == null || namespace === '') ? null : String(namespace);
  return dom.locateNamespace(namespaceLookupNid(node), null) === want;
}
// https://dom.spec.whatwg.org/#dom-node-lookupprefix
function nodeLookupPrefix(node, namespace) {
  if (namespace == null || namespace === '') return null;
  return dom.locatePrefix(namespaceLookupNid(node), String(namespace));
}
// DOM "replace all" with `node` (a fragment's children, or none for null) — replaceChildren's and the textContent
// setter's.
function replaceAllChildren(parent, node) {
  changeChildren(parent, ALL_CHILDREN, nodesOf(node), null);
}
export function appendChild(node, child) {
  assertNodeArg(child);
  dom.checkInsertion(child, node, null, false);
  return appendValid(node, child);
}
// DOM "append" of `child`, its pre-insertion validity ensured.
function appendValid(node, child) {
  changeChildren(node, null, nodesOf(child), null);
  return child;
}
export function removeChild(node, child) {
  assertNodeArg(child);
  changeChildren(node, child, NO_NODES, null);
  return child;
}
export function insertBefore(node, child, ref) {
  assertNodeArg(child);
  if (ref != null) assertNodeArg(ref);
  // (…its validity ensured, and the reference child: the node's next sibling where it is the node)
  const reference = dom.checkInsertion(child, node, ref, false);
  changeChildren(node, null, nodesOf(child), reference);
  return child;
}
// https://dom.spec.whatwg.org/#concept-node-replace — same validity as pre-insertion but the document-child constraints
// exclude `old` (the node being replaced), and `old` must itself be a child (NotFoundError).
export function replaceChild(node, neu, old) {
  assertNodeArg(neu);
  assertNodeArg(old);
  const reference = dom.checkInsertion(neu, node, old, true);
  // Replacing a node with itself: `old` is removed and inserted back before its former next sibling — two mutations,
  // a removal then an addition, which observers see (DOM "replace" steps 7/11/13 with node === child).
  if (neu === old) {
    removeChild(node, old);
    insertBefore(node, neu, reference);
    return old;
  }
  changeChildren(node, old, nodesOf(neu), reference);
  return old;
}

// What IS a node — any realm's, not an object inheriting from one (`Object.create(textNode)`): what an IDL brand check and a
// conversion to an interface type take — its type is its own (node-identity.js `isNodeObject`).
registerInterface('Node', isNodeObject);
// Node's members (generated/bindings.js): a node's own steps, by its type where the kinds answer apart (`nodeValueOf`,
// `textContentOf`, … — a Document's ownerDocument is null, a shadow root has no parentNode).
// (…an accessor of the tree's checks its `this` itself, in its answer: `selfChecked`, gen_bindings.mjs)
function illegalInvocation() {
  throw new TypeError('Illegal invocation');
}
// …the engine's, from the node's handle, which nothing but a node's object has: undefined for anything else.
function relativeOfSelf(self, kind) {
  const found = dom.relativeNode(nodeArgOf(self), kind);
  return found === undefined ? illegalInvocation() : found;
}
const Node = defineNode(EventTarget, {
  get_nodeType: (self) => nodeObjectTypeOf(self) ?? illegalInvocation(),
  get_nodeName: nodeNameOf,
  get_baseURI: baseURIOf,
  get_isConnected: isConnected,
  get_ownerDocument: (node) => (nodeTypeOf(node) === NODE_DOC ? null : nodeDocumentOf(node)),
  getRootNode: rootNodeOf,
  // (…the tree's accessors the engine's to answer: `relativeOf`)
  get_parentNode: (self) => relativeOfSelf(self, RELATIVE_PARENT),
  get_parentElement: (self) => relativeOfSelf(self, RELATIVE_PARENT_ELEMENT),
  hasChildNodes: (node) => childCountOf(node, false) > 0,
  get_childNodes: sameObject('childNodes', childNodeList),
  get_firstChild: (self) => relativeOfSelf(self, RELATIVE_FIRST_CHILD),
  get_lastChild: (self) => relativeOfSelf(self, RELATIVE_LAST_CHILD),
  get_previousSibling: (self) => relativeOfSelf(self, RELATIVE_PREVIOUS),
  get_nextSibling: (self) => relativeOfSelf(self, RELATIVE_NEXT),
  // (…`DOMString?`: null is the empty string to a node whose value can be set)
  get_nodeValue: nodeValueOf,
  set_nodeValue(node, value) { setNodeValue(node, writtenTo(node, value === null ? '' : value)); },
  // (…the engine's, from the node's handle — but an Attr's, its value, which the bindings hold)
  get_textContent(self) {
    const text = dom.textContent(self);
    return text === undefined ? illegalInvocation() : text === false ? attrValueOf(self) : text;
  },
  set_textContent(node, value) { setTextContent(node, writtenTo(node, value === null ? '' : value)); },
  normalize: normalizeNode,
  cloneNode: (node, deep) => cloneNode(node, deep),
  isEqualNode,
  isSameNode: (node, other) => node === other,
  compareDocumentPosition,
  contains: nodeContains,
  lookupPrefix: nodeLookupPrefix,
  lookupNamespaceURI: nodeLookupNamespaceURI,
  isDefaultNamespace: nodeIsDefaultNamespace,
  insertBefore,
  appendChild,
  replaceChild,
  removeChild
});
// Node.prototype, every realm's, known by an identity of no node's (node-identity.js `markNodePrototype`): what tells
// EventTarget's members an object that inherits from it, and so is no EventTarget of its own (events.js
// `isEventTarget`) — no key a page could read or forge.
markNodePrototype(Node.prototype);

// CharacterData (https://dom.spec.whatwg.org/#interface-characterdata) — the
// shared base of Text / Comment / CDATASection / ProcessingInstruction. Real
// class (not a Text alias) so the prototype chain is `Text`/`Comment` →
// `CharacterData` → `Node`, which `instanceof` and the WPT constructor tests
// require. Subclasses set their own `nodeType` + `nodeName`.
// CharacterData (generated/bindings.js `classOnly`): a node of it is told by its type.
const CHARACTER_DATA_TYPES = new InternalSet([NODE_TEXT, NODE_CDATA, NODE_PI, NODE_COMMENT]);
registerInterface('CharacterData', (o) => CHARACTER_DATA_TYPES.has(nodeObjectTypeOf(o)));
// The HTML insertion methods (below) of NonDocumentTypeChildNode's, a mixin whose sinks are named `Node`'s.
const childHTMLMembers = {
  beforeHTML,
  afterHTML,
  replaceWithHTML,
  beforeHTMLUnsafe(node, html, options) { unsafely(beforeHTML, 'Node beforeHTMLUnsafe', node, html, options); },
  afterHTMLUnsafe(node, html, options) { unsafely(afterHTML, 'Node afterHTMLUnsafe', node, html, options); },
  replaceWithHTMLUnsafe(node, html, options) { unsafely(replaceWithHTML, 'Node replaceWithHTMLUnsafe', node, html, options); },
  streamBeforeHTML,
  streamAfterHTML,
  streamReplaceWithHTML,
  streamBeforeHTMLUnsafe(node, options) { return streamUnsafely(streamBeforeHTML, 'Node streamBeforeHTMLUnsafe', node, options); },
  streamAfterHTMLUnsafe(node, options) { return streamUnsafely(streamAfterHTML, 'Node streamAfterHTMLUnsafe', node, options); },
  streamReplaceWithHTMLUnsafe(node, options) { return streamUnsafely(streamReplaceWithHTML, 'Node streamReplaceWithHTMLUnsafe', node, options); }
};
const CharacterData = defineCharacterData(Node, {
  get_data: dataOf,
  set_data: setData,
  get_length(node) { return dataOf(node).length; },
  // (…offsets and counts are UTF-16 code units, JS string indexing)
  substringData(node, offset, count) {
    if (offset > dataOf(node).length) throw new DOMException('The offset is greater than the data length.', 'IndexSizeError');
    return stringSlice(dataOf(node), offset, offset + count);   // slice clamps the end to the length
  },
  appendData(node, data) { replaceData(node, dataOf(node).length, 0, data); },
  insertData(node, offset, data) { replaceData(node, offset, 0, data); },
  deleteData(node, offset, count) { replaceData(node, offset, count, ''); },
  replaceData(node, offset, count, data) { replaceData(node, offset, count, data); },
  get_previousElementSibling: previousElementSiblingOf,
  get_nextElementSibling: nextElementSiblingOf,
  before: childNodeBefore,
  after: childNodeAfter,
  replaceWith: childNodeReplaceWith,
  remove: childNodeRemove,
  ...childHTMLMembers
});
// The character data, the engine's: the arena's, as the string the node's handle holds (native-query-shadow.js
// `dataOf`) — written by `storeData` and `appendData`, the two doors every write passes (the parser coalescing text,
// splitText, replaceData, a range extraction's clones…), which queue nothing.
function storeData(node, data) { dom.setData(node, data); }
// …an append sends only what it appends: the parser coalescing a long text and an `appendData` loop append chunk by
// chunk, and re-sending the whole string each time made both quadratic.
export function appendData(node, s) { dom.appendData(node, s); }
// DOM "replace data": `count` UTF-16 code units from `offset` replaced with `str` — the engine's whole
// (character_data.rs: the count clamped to the data, the record — always, even of a no-op like `appendData("")` — the
// live ranges, the data, the generations, a `<style>`'s block, an `<?xml-stylesheet?>`'s sheet), and then what the
// bindings take of it; an offset past the data an IndexSizeError, data longer than a string can be a RangeError — as
// V8's own string operations throw — before anything changed. A processing instruction's attributes are read from its
// data again when next asked for: a map it wrote that its data does not parse back to is gone.
function replaceData(node, offset, count, str) {
  const refused = dom.replaceData(node, offset, count, str);
  if (refused === OFFSET_PAST_DATA) {
    throw new DOMException('The offset is greater than the data length.', 'IndexSizeError');
  }
  if (refused === TOO_LONG) throw new RangeError('Invalid string length');
  engineWritten();
  if (nodeTypeOf(node) === NODE_PI) setPIAttributes(node, null, null);
}
// Setting `data` (or `nodeValue` / `textContent`, which proxy through here) is "replace data" over the whole node —
// even to the value it has: the live ranges inside collapse to 0, a `characterData` record is queued, and a `<style>`
// parent's block is updated (Chrome: a new sheet).
function setData(node, next) {
  replaceData(node, 0, dataOf(node).length, next);
}

// The nodes the constructors, the factories and the engine's nodes' objects (`engineNodeObject`) are made by, each of its
// interface or of the NewTarget a page constructs. One the engine made has its data and its node document already: no more
// than its object is made here, and bound to it (`registerNativeNode`, before which `makingEngineObject` is asked: it ends
// the making). `doc` is the node document — the current global object's associated Document for a constructor's (DOM: their
// steps), none in a realm with no document (a worker's).
// (…`doctype` a doctype's name and identifiers)
function boundNode(self, doc, doctype) {
  const engine = makingEngineObject();
  registerNativeNode(self, doctype);
  if (!engine && doc) setNodeDocumentOf(self, doc);
  return self;
}
// …character data's, a CDATASection's a text to the arena, which XML serializes as a CDATA section;
function characterDataNode(newTarget, type, data, doc) {
  const self = nodeObject(newTarget, type);
  if (!makingEngineObject()) storeData(self, data);
  return boundNode(self, doc);
}
// …a DocumentFragment's;
const fragmentNode = (newTarget, doc) => boundNode(nodeObject(newTarget, NODE_FRAGMENT), doc);
// …and of one of these types, for `doc`.
function nodeOfType(type, data, doc) {
  switch (type) {
    case NODE_TEXT:    return characterDataNode(Text, type, data, doc);
    case NODE_CDATA:   return characterDataNode(CDATASection, type, data, doc);
    case NODE_COMMENT: return characterDataNode(Comment, type, data, doc);
    default:           return fragmentNode(DocumentFragment, doc);
  }
}
// A node a step of `by` makes, of `by`'s relevant realm (`makingRealmOf`): what that realm's `step` (`NATIVE_REALM`) makes.
export function madeBy(by, step, a, b, c, d, e) {
  const realm = makingRealmOf(by);
  return realm === null ? NATIVE_REALM[step](a, b, c, d, e) : inRealm(realm, step, a, b, c, d, e);
}
// …the collections its members answer with, live or a selector's matches, as many times as they are asked.
const collectionFor = (node, query, generation) => madeBy(node, 'liveHTMLCollection', query, generation);
const matchesFor = (node, selectors) => madeBy(node, 'nodeList', selectAll(node, selectors));
// …a factory's, a converted string's: one of a type, for the document `doc`, which makes it unless another node does.
const nodeMadeFor = (doc, type, data, by = doc) => madeBy(by, 'nodeOfType', type, data, doc);

// DOM "split a Text node" — the engine's whole (character_data.rs `split_text`): the new node with the data past
// `offset`, inserted after this one, the live ranges split, the data cut; then what the insertion ends with, as a change
// of children's (`changeFinished`).
function splitTextNode(node, offset) {
  const made = dom.splitText(node, offset, CHANGE_STEPS);
  if (made === OFFSET_PAST_DATA) {
    throw new DOMException('Index or size is negative or greater than the allowed amount', 'IndexSizeError');
  }
  finishChanges(made, 1);
  return made[0];
}
// Text (generated/bindings.js `made`): a node of it is told by its type, a CDATASection's too.
const Text = defineText(CharacterData, {
  brand(o) { const type = nodeObjectTypeOf(o); return type === NODE_TEXT || type === NODE_CDATA; },
  construct: (newTarget, data) => characterDataNode(newTarget, NODE_TEXT, data, globalThis.document),
  // Per DOM spec: split this text node into two at `offset`, keep the
  // prefix in `this`, return a new Text sibling holding the suffix
  // and inserted into the parent right after `this`. Discourse's
  // `HighlightedSearch` modifier calls splitText to wrap matched
  // substrings in `<span class="d-highlighted">`.
  // Discourse's `HighlightedSearch` wraps matches by it.
  splitText: (node, offset) => splitTextNode(node, offset),
  // DOM `Text.wholeText`: the concatenated data of this node and its contiguous
  // Text-node siblings (the run of adjacent Text / CDATASection nodes), in tree
  // order. A non-Text sibling — or no parent — bounds the run.
  get_wholeText: (node) => dom.wholeText(node),

  // Slottable (Text and Element alone): the slot this text node is assigned to in an open shadow tree.
  get_assignedSlot(node) { return findSlotForSlottable(node, true); }
});
// Comment (generated/bindings.js `made`): serialised as `<!--data-->` — a CharacterData, no Text (Trix's `<!--block-->`
// markers, which it strips from `innerHTML`, would leak through as text).
const Comment = defineComment(CharacterData, {
  brand: (o) => nodeObjectTypeOf(o) === NODE_COMMENT,
  construct: (newTarget, data) => characterDataNode(newTarget, NODE_COMMENT, data, globalThis.document)
});

// CDATASection (XML only, made by the platform alone: `document.createCDATASection(data)` on an XML document) — a Text
// carrying literal character data.
registerInterface('CDATASection', (o) => nodeObjectTypeOf(o) === NODE_CDATA);
const CDATASection = defineCDATASection(Text, {});

// XML's "Name" production — stricter than the HTML-lenient element/attribute local-name checks (U+00B7 a NameChar but
// no NameStartChar): a processing instruction's target, the engine's (xml_parse.rs `is_xml_name`).
const isXMLName = (s) => dom.xmlName(s);

// ProcessingInstruction node (nodeType 7) — a CharacterData leaf carrying a read-only `target` plus `data`, and an
// attribute map (DOM §4.13): the pseudo-attributes of its data, parsed by the xml-stylesheet rules, which its data
// changes update and its attribute members write back as data. Made by `new ProcessingInstruction(target, data)` (its
// global's document's), `document.createProcessingInstruction`, and the XML parser.
function piNode(newTarget, target, data, doc) {
  const self = nodeObject(newTarget, NODE_PI);
  stampPI(self, target);
  if (!makingEngineObject()) storeData(self, data);
  return boundNode(self, doc);
}
// "Update attributes from data", where the data changed since its map was read from it or written as it: its
// pseudo-attributes, or none where it has no such syntax.
function piAttributeMap(pi) {
  const data = dataOf(pi);
  let map = piAttributesOf(pi, data);
  if (map === null) setPIAttributes(pi, map = pseudoAttributesOf(data), data);
  return map;
}
// "Update data from attributes": the data the engine writes of the map (character_data.rs `pseudo_attributes_data`), the
// whole of its data — the map kept as it is, not read back from it. (…a copy of its map changed: a write that throws —
// data longer than a string can be — leaves both as they were)
function writePIAttributes(pi, map) {
  replaceData(pi, 0, dataOf(pi).length, dom.pseudoAttributesData(map));
  setPIAttributes(pi, map, dataOf(pi));
}
// "Initialize a ProcessingInstruction": its target an XML Name, its data no instruction's end.
function checkProcessingInstruction(fail, target, data) {
  if (!isXMLName(target)) throw new DOMException(`${fail}The target provided ('${target}') is not a valid name.`, 'InvalidCharacterError');
  if (stringIncludes(data, '?>')) throw new DOMException(`${fail}The data provided ('${data}') contains '?>'.`, 'InvalidCharacterError');
}
// Its data's pseudo-attributes (xml-stylesheet §3), the engine's parse (character_data.rs `pseudo_attributes`): a map of
// names to the values decoded, in their order — empty where the data is no such list.
function pseudoAttributesOf(data) {
  const flat = dom.pseudoAttributes(data), map = new InternalMap();
  if (flat !== null) for (let i = 0; i < flat.length; i += 2) map.set(flat[i], flat[i + 1]);
  return map;
}
// (…an XML Name, and a value of XML's characters, else an InvalidCharacterError: whatwg/dom#1524, where DOM's text takes
// any name an attribute may have and any value, which the data written of them may not parse back to)
function checkPIAttributeName(member, name) {
  if (!isXMLName(name)) {
    throw new DOMException(`Failed to execute '${member}' on 'ProcessingInstruction': '${name}' is not a valid attribute name.`, 'InvalidCharacterError');
  }
}
// CSSOM LinkStyle: an `<?xml-stylesheet?>` PI's associated CSSStyleSheet (mirrors `<link rel=stylesheet>`) — by its
// pseudo-attributes (`href="…" type="…"`), none where its data has no such syntax, nor for one outside its document's
// prolog, of another type than CSS, or an alternate with no title: the engine's to say, as for the cascade
// (sheet_owners.rs `associates_sheet`). (dom/nodes/ProcessingInstruction-escapes-1.xhtml) Its sheet is a new one each
// time it is inserted, the one before left with no owner (sheet_owners.rs) — as it is removed.
function piSheet(pi) {
  if (piTargetOf(pi) !== 'xml-stylesheet' || !dom.associatesSheet(nidOf(pi))) return null;
  const attrs = piAttributeMap(pi);
  const href = attrs.get('href');
  const had = ownerSheetOf(pi);
  if (had !== null) return had;
  // (…none before its document has one: sheet_feed.rs `fetched_sheet`)
  const made = fetchedSheet(pi);
  if (!made) return null;
  const media = attrs.get('media') || '';
  const sheet = rareDataOf(pi, true).sheet = ownedStyleSheet(made.id, pi, { href: resolveURLValue(pi, href) ?? href, media, title: attrs.get('title') || null });
  // (…which shows it: the PI's next sheet a new one, the object a script holds keeping the rules it had)
  dom.ownerSheetShown(nidOf(pi));
  return sheet;
}
// ProcessingInstruction's members, and CSSOM's LinkStyle (generated/bindings.js `made`).
const ProcessingInstruction = defineProcessingInstruction(CharacterData, {
  brand: (o) => nodeObjectTypeOf(o) === NODE_PI,
  construct(newTarget, target, data) {
    checkProcessingInstruction("Failed to construct 'ProcessingInstruction': ", target, data);
    return piNode(newTarget, target, data, globalThis.document);
  },
  get_target(pi) { return piTargetOf(pi); },
  hasAttributes: (pi) => piAttributeMap(pi).size > 0,
  getAttributeNames: (pi) => listFrom(keysOf(piAttributeMap(pi))),
  getAttribute(pi, name) {
    const value = piAttributeMap(pi).get(name);
    return value === undefined ? null : value;
  },
  setAttribute(pi, name, value) {
    checkPIAttributeName('setAttribute', name);
    if (!dom.xmlChars(value)) {
      throw new DOMException("Failed to execute 'setAttribute' on 'ProcessingInstruction': The value provided has a character XML does not allow.", 'InvalidCharacterError');
    }
    const map = new InternalMap(piAttributeMap(pi));
    map.set(name, value);
    writePIAttributes(pi, map);
  },
  removeAttribute(pi, name) {
    if (!piAttributeMap(pi).has(name)) return;
    const map = new InternalMap(piAttributeMap(pi));
    map.delete(name);
    writePIAttributes(pi, map);
  },
  toggleAttribute(pi, name, force) {
    checkPIAttributeName('toggleAttribute', name);
    const map = new InternalMap(piAttributeMap(pi));
    if (!map.has(name)) {
      if (force === false) return false;
      map.set(name, '');
      writePIAttributes(pi, map);
      return true;
    }
    if (force === true) return true;
    map.delete(name);
    writePIAttributes(pi, map);
    return false;
  },
  hasAttribute: (pi, name) => piAttributeMap(pi).has(name),
  get_sheet: (pi) => piSheet(pi)
});

// Real Attr node (nodeType 2). Bound to an owner element it is a *view* over
// that element's attribute store (`attr.value` tracks live changes and writes
// through), so the element's attribute store (`attrsOf`) stays the single source of truth
// for the hot read paths (cascade / serialization). Detached
// (createAttribute, removeAttributeNode) it carries its own value. Identity is
// stable per (element, stored-key) through the cache in the element's rare data (`attrNodes`): its own state is
// node-identity.js's (`stampAttr`).
function attributeNode(localName, namespace, prefix, value, doc) {
  const self = namedNodeObject(Attr, NODE_ATTRIBUTE, namespace, prefix, localName, undefined);
  stampAttr(self, value);
  setNodeDocumentOf(self, doc);
  return self;
}
// Its value: its element's attribute while it is one of its element's, its own while it is not.
export function attrValueOf(attr) {
  const el = attrOwnerOf(attr), key = attrStoreKeyOf(attr);
  if (el && key != null && reflectApply(objectHasOwnProperty, attrsOf(el), [key])) {
    return attrsOf(el)[key];
  }
  return attrOwnValueOf(attr);
}
function setAttrValue(attr, v) {
  const s = String(v);
  const el = attrOwnerOf(attr), key = attrStoreKeyOf(attr);
  if (el && key != null) setAttrNodeValue(el, key, s);
  setAttrOwnValue(attr, s);
}
// An attribute's qualified name: its prefix and local name.
function attrQualifiedName(attr) {
  const prefix = prefixOf(attr);
  return prefix ? prefix + ':' + localNameOf(attr) : localNameOf(attr);
}
// DOM's `nodeName`, by the node's type — the one its constructor gave it, whatever its prototype is now
// (`Reflect.construct(Text, ['x'], Comment)` is a Text, `#text`).
export function nodeNameOf(node) {
  switch (nodeTypeOf(node)) {
    case NODE_ELEMENT:   return elementNameOf(node);
    case NODE_ATTRIBUTE: return attrQualifiedName(node);
    case NODE_TEXT:      return '#text';
    case NODE_CDATA:     return '#cdata-section';
    case NODE_PI:        return piTargetOf(node);
    case NODE_COMMENT:   return '#comment';
    case NODE_DOC:       return '#document';
    case NODE_DOCTYPE:   return doctypeField(node, 0);
    case NODE_FRAGMENT:  return '#document-fragment';
  }
}
// …an element's, its `tagName`: the qualified name, ASCII-uppercased only for an HTML-namespace element whose node
// document is an HTML document (so an element in an XML/XHTML iframe document keeps its case) — the engine's, from the
// element itself, its name and its document's kind in the one call; one of another namespace keeps its case whatever
// its document, its name read here.
function elementNameOf(el) {
  if (namespaceOf(el) === HTML_NS) return dom.elementTagName(el);
  const prefix = prefixOf(el);
  return prefix ? prefix + ':' + localNameOf(el) : localNameOf(el);
}
// Attr (generated/bindings.js `classOnly`), made by the platform alone.
registerInterface('Attr', (o) => nodeObjectTypeOf(o) === NODE_ATTRIBUTE);
const Attr = defineAttr(Node, {
  get_namespaceURI: (attr) => namespaceOf(attr),
  get_prefix: (attr) => prefixOf(attr),
  get_localName: (attr) => localNameOf(attr),
  get_name: attrQualifiedName,
  get_value: (attr) => attrValueOf(attr),
  set_value(attr, value) { setAttrValue(attr, trustedAttributeNode(attrOwnerOf(attr), attr, value)); },
  get_ownerElement: attrOwnerOf,
  get_specified: () => true
});

// DocumentType node (e.g. `<!DOCTYPE html>`) — a leaf node carrying name / publicId / systemId, the engine's
// (generated/bindings.js `classOnly`), made by the platform alone: `document.implementation.createDocumentType`, a parser.
const doctypeNode = (name, publicId, systemId, doc) => boundNode(nodeObject(DocumentType, NODE_DOCTYPE), doc, [name, publicId, systemId]);
registerInterface('DocumentType', (o) => nodeObjectTypeOf(o) === NODE_DOCTYPE);
const DocumentType = defineDocumentType(Node, {
  get_name(dt) { return doctypeField(dt, 0); },
  get_publicId(dt) { return doctypeField(dt, 1); },
  get_systemId(dt) { return doctypeField(dt, 2); },
  before: childNodeBefore,
  after: childNodeAfter,
  replaceWith: childNodeReplaceWith,
  remove: childNodeRemove
});

// A form's `action` / a submitter's `formaction` value as a URL — what those IDL attributes return, and what a
// submission navigates to: the form document's ADDRESS where it is absent or empty, else the value resolved against
// the document's BASE URL (they differ under a <base>), a special URL's query in the document's encoding
// ("encoding-parse-and-serialize a URL"); a value that does not parse is returned as it is. A submission asks this, not
// the IDL attribute: a control named `action` shadows that on its form (named property access), as a page may.
export function submissionURL(el, value) {
  const doc = nodeDocumentOf(el);
  if (value == null || value === '') return documentURL(doc);
  return parseDocumentURL(doc, value) ?? String(value);
}

// A frame realm's document no longer fully active, just BEFORE its V8 context is disposed — run by a frame's removal or
// navigation (`disposeRealm`) and by the page's leave for each frame realm going with it (v8_runtime.rb): the engine's,
// which runs none of its tasks from then on (navigables.rs `neuterRealm`) — a timer, an animation frame callback its
// window's own `setTimeout` / `requestAnimationFrame` still sets, called through a reference held to it (an
// `iframe.contentWindow` captured before the iframe went), answers an id and is never run, timers.rs
// `takes_page_timers` (even one its own last task sets as it removes its frame: only the engine's own tasks run on to
// that step's end); a clear is a no-op (html/webappapis/timers/settimeout-detached-iframe.html) — those functions the
// window's own, as they stay in Chrome and Firefox.
hostSteps.neuterDetachedWindow = function (realmId) {
  if (realmId == null) return;
  let win;
  try { win = hostNamespace.contextGlobal(realmId); } catch (_) { return; }
  if (!win) return;
  try {
    // (…nothing waiting on its document goes ahead — an image's data. Its browsing context gone with it where the frame
    // was removed — `closed` — the engine says from its navigable: navigables.rs `browsingContextDiscarded`. A frame
    // navigated keeps its browsing context, which its old window still reads — Chrome's WindowProxy goes on to the new
    // one.)
    dom.neuterRealm(realmId);
    // (…and the platform's own tasks queued on it — a message to one of its ports, from a realm still live — and the
    // microtasks its `queueMicrotask` would queue: timers.js)
    hooksOf(win)?.neuterTasks();
    // …its fetches ended, a body still coming too, as HTML "destroy a document" aborts it: a promise another realm waits on
    // is rejected.
    hooksOf(win)?.abortFetchRequests?.();
    hooksOf(win)?.endXhrRequests?.();
    // (…and the streams of HTML into it: "document destroyed steps")
    hooksOf(win)?.endHtmlStreams();
    // A disconnected / discarded browsing context is no longer a service-worker client, so a
    // reference retained to its `navigator.serviceWorker` (captured before removal) must report
    // `controller === null` (controller-on-disconnect). Runs while the realm is still alive, just
    // before disposal.
    stepsOf(win)?.swClientDiscarded();
  } catch (_) {}
};

// The documents made hidden as they unload (HTML "unload a document": "update the visibility state of document to
// 'hidden'", after its pagehide, firing `visibilitychange` at it) — this realm's own, the one its window shows: the
// engine's, `STATE_HIDDEN`.
const documentHidden = (doc) => defaultViewOf(doc) === null || hasState(doc, STATE_HIDDEN);
realmHooks.hideDocument = function () {
  const doc = globalThis.document;
  if (!doc || hasState(doc, STATE_HIDDEN)) return;
  setStateBit(doc, STATE_HIDDEN, true);
  realmHooks.queueHiddenEntry();
  realmHooks.viewTransitionHidden();
  // (…ungated: it bubbles to the window, whose listeners are as much its audience — once per document)
  dispatchWithOnHandler(doc, new Event('visibilitychange', { __proto__: null, bubbles: true }));
};

// A navigation of a frame whose document is being unloaded — a teardown handler of its own re-navigating it — is
// ignored (HTML "navigate" step 13, the document's unload counter above 0): it would tear the document down again, and
// the navigation unloading it is the one that wins (Chrome). So is one of a frame a traversal planned makes the document
// of again, its ongoing navigation "traversal" ("navigate" step 12; Chrome and Firefox: never requested).
function navigationIgnored(realm) {
  return realm != null && (dom.unloading(realm) || dom.navigableTraversing(realm));
}

// Before a frame's document is navigated away it is asked whether it may be (HTML "check if unloading is canceled"):
// `beforeunload` at it and then at each of its frames' documents, every one before any is unloaded (Chrome:
// c:beforeunload, g:beforeunload, then their teardown — `tearDown`) — its unload counter raised while its handlers run,
// so a navigation one of them makes is ignored. realmHooks.fireBeforeUnload self-gates on a handler being present, so
// the common handler-less src swap pays nothing beyond the realm lookup. A frame a handler removed meanwhile — its
// navigable destroyed then, its document's teardown waiting for its handlers to be done — is torn down once they are,
// and the navigation goes no further: false.
// (…the user declining the prompt a handler asked for answered 'canceled', and one confirmed 'shown': a check over more
// documents than this walk's asks the user no second time — `shown`, a traversal's frames: browser.rb
// `unload_traversed_frames`)
function promptToUnload(realm, traversal, shown = false) {
  const verdict = promptDocumentToUnload(realm, traversal, shown);
  if (verdict === PROMPT_REMOVED) {
    destroyFrame(realm, false);
    return false;
  }
  return verdict === PROMPT_CANCELED ? 'canceled' : verdict === PROMPT_SHOWN ? 'shown' : true;
}
// (…the page's, or a window's, as the host begins a navigation of it, which aborts it where it goes on — but one to a `mailto:`
// URL, handed to external software with nothing of the document ended: Firefox 162 and the text, where Chrome 159 drops its load
// (`location`'s, which both drop it for, aborts it as it begins) — or, `traversal`, applies a traversal's step: navigables.rs
// `session_history_takes`)
hostSteps.promptToUnload = (traversal = false, url = '') => {
  const goesOn = mayUnload(traversal);
  if (goesOn && !traversal && !isMailto(url)) dom.abortForNavigation();
  return goesOn;
};
const isMailto = (url) => stringStartsWith(url, 'mailto:');
const mayUnload = (traversal) => promptDocumentToUnload(realmHooks.realmId(), traversal) !== PROMPT_CANCELED;
// …as a script navigates realm `realm`'s document, its setter or method still to return (location_navigation.rs `may_unload`):
// a frame's asked from its container's realm, which destroys it where a handler removed it. Whether it may be unloaded.
hostSteps.askToUnload = (realm) => {
  if (realm !== realmHooks.realmId()) return stepsOf(realmGlobalOf(realm)).askToUnload(realm);
  const parent = rawWindowOf(realmHooks.parent);
  return dom.nested() && parent ? stepsOf(parent).mayUnloadFrame(realmHooks.realmId()) : mayUnload(false);
};
hostSteps.mayUnloadFrame = mayUnloadFrame;
// …and, going on, a frame's document aborted, its container's attributes having begun the navigation.
hostSteps.abortForNavigation = () => dom.abortForNavigation();
function mayUnloadFrame(realm) {
  const asked = promptToUnload(realm);
  return asked !== false && asked !== 'canceled';
}
function promptDocumentToUnload(realm, traversal = false, shown = false) {
  const walk = dom.promptWalk(realm, traversal, shown);
  let verdict, removed;
  try {
    for (let id; (id = dom.walkNext(walk)) >= 0;) {
      try {
        if (hooksOf(realmGlobalOf(id))?.fireBeforeUnload?.() === true && dom.promptShows(walk)) {
          dom.promptAnswered(walk, hostObject.modalDialog('beforeunload', '', null, id) !== false);
        }
      } catch (_) {}
    }
  } finally {
    verdict = dom.promptVerdict(walk);
    removed = dom.walkEnd(walk);
  }
  for (let i = 0; i < removed.length; i++) { const id = removed[i]; destroyFrame(id, false); }
  return verdict;
}

// A teardown of a realm's document and its descendants' (HTML "unload a document and its descendants", then "destroy" of
// what it unloaded), what it is for by number (unload_walks.rs `Teardown`): its navigable going on to a document made in
// another realm; in that realm, whose Window the next document keeps; destroyed — its container removed — with no
// pagehide nor unload fired, or with them where a document above it is unloading; the page's or a window's, the host's.
// The order and what each step does are the engine's: each document unloaded before its frames', which go as they were made
// (Chrome and Firefox; HTML has it after theirs), each one's unload counter raised as the walk reaches it, so a handler
// navigating it is ignored, and lowered once all are destroyed; its frames' discarded with it — a frame's unload handler
// still reaching a sibling's document, unloaded but not yet gone — its realm and theirs then disposed, deepest first, whatever the handlers did to the tree.
// A document's teardown events fire while its navigable's active document it still is — `frameElement` the container in
// its pagehide / unload (Chrome, Firefox) — the caller taking it off the navigable after.
function tearDown(root, teardown) {
  const walk = dom.teardown(root, teardown);
  try {
    for (let step; (step = dom.teardownNext(walk)) >= 0;) {
      const id = step >> STEP_BITS;
      if (step & STEP_DISPOSE) disposeRealm(id, (step & STEP_KEEP_PROXIES) !== 0);
      else unloadDocument(id, step);
    }
  } finally {
    dom.walkEnd(walk);
  }
}
// …the page's, or a window's the host closes or navigates: its document and its frames', each unload counter raised
// while it unloads — a document.write or a dialog of one of its handlers ignored — and lowered once all
// have, before the host makes the next document (in the realm id the page reuses). Its session history entry is the
// host's (browser.rb `capture_left_page_state`). (`closing` where the window closes)
// Returns whether its handlers began a navigation of the page (navigation_plan.rs `plan_hidden`).
hostSteps.fireWindowUnloadDeep = (closing = false) => {
  tearDown(realmHooks.realmId(), closing ? TEARDOWN_CLOSING : TEARDOWN_HOST);
  return dom.hiddenNavigationBegun();
};
function unloadDocument(id, step) {
  try {
    const hooks = hooksOf(realmGlobalOf(id));
    if (!hooks) return;
    // The teardown pair (HTML "unload a document"): pagehide + unload, in the dying realm, BEFORE its window is neutered
    // — a keepalive fetch issued from these handlers must still reach a working host boundary.
    if (step & STEP_EVENTS) hooks.fireWindowUnload?.();
    // (…its session history entry's persisted state — its controls' values — saved as its handlers left them: Chrome
    // restores a value a pagehide handler wrote. A frame unloaded with the page's document keeps it for a traversal back,
    // which makes that document again: session_history.rs `leftFrameEntry`.)
    const left = (step & STEP_SAVE) && hostObject.frameUnloaded ? dom.leftFrameEntry(id) : null;
    if (left !== null) hostObject.frameUnloaded(id, left[0], left[1]);
    // …and its connections made to disappear (HTML "unloading document cleanup steps"): the host would otherwise go on
    // delivering into a realm being disposed, and the top window's maps would keep it alive.
    hooks.dropWebSockets?.();
    hooks.dropEventSources?.();
    hooks.dropLongPolls?.();
    // (…and the fetches its service worker has yet to answer terminated: HTML "destroy a document" aborts it)
    hooks.abortWorkerRequests?.();
  } catch (_) {}
}
// (…navigating a browsing context DISCARDS its descendants' — their realms disposed with it, so a reference held to a
// now-detached child frame (`iframe.contentWindow` after its containing document navigated away) resolves to null rather
// than a stale live window, and no child realm leaks per navigation)
function disposeRealm(id, keepProxies) {
  hostSteps.neuterDetachedWindow(id);   // a retained contentWindow stays inert, not throwing
  // (…the host's to dispose, which drops every realm's WindowProxy of its window — it would pin the dead global, every
  // removed frame's realm, until the isolate ran out of memory, and be handed back stale — but where `keepProxies`: the
  // window of a navigable that goes on to another document, its container still standing, whose next document's window
  // they are then (`realmHooks.retargetWindowProxy`; the navigable destroyed first, they go with it: handles.js))
  if (hostObject.disposeFrameRealm) {
    try { hostObject.disposeFrameRealm(id, keepProxies); } catch (_) {}
  }
  // (…and this document's load, which the frame's may have delayed, asked about again: the frame delays it no more)
  realmHooks.loadBlockerSettled();
}

// …and the host's own navigation of a frame (a link or a form in it, its `location` set — the host fetching the new
// document and rebuilding the frame's realm): its document prompted before the fetch — false when a handler removed
// the frame, the navigation then going no further — and torn down the same way when the response is in, before the host
// disposes what is left: false again when a teardown handler removed the frame, nothing for the response to go into.
hostSteps.promptToUnloadFrame = (realm, traversal = false, shown = false, url = '') => {
  const verdict = promptToUnload(realm, traversal, shown);
  // (…its document aborted, as the page's is, and the load of this one, and of those around it, fired where that waited for no
  // more than the frame's, and its form's submission delays none: ahead of the request, as the browsers fire it while that is
  // under way)
  if (!traversal && !isMailto(url) && verdict !== false && verdict !== 'canceled' && stepsOf(realmGlobalOf(realm))?.abortForNavigation()) realmHooks.framesLetGo();
  return verdict;
};
// …and a frame's container removed (handles.js `discardBrowsingContext`): its navigable destroyed — its session history
// with it — its documents destroyed and its realms disposed, no prompt asked; `unloaded` where it is removed by a handler
// of a document unloading above it, which HTML "unload a document and its descendants" unloads first.
function destroyFrame(realm, unloaded) {
  tearDown(realm, unloaded ? TEARDOWN_DESTROYED_UNLOADED : TEARDOWN_DESTROYED);
}
realmHooks.destroyFrame = destroyFrame;
// A frame's navigation committing pushes the session history entry it was to push (`FN_URL_HISTORY`), the outgoing
// document — realm `realm`, alive still — snapshotted for a traversal back: one entry however many `src` writes came
// before the commit, the frame's current entry the old document's until then (Chrome). The host's bookkeeping, which
// no failure of may reach the page.
function recordFrameHistory(frameEl, realm) {
  const url = takeFrameNavUrl(frameEl, FN_URL_HISTORY);
  if (url === undefined || realm == null || !hostObject.recordFrameNav) return;
  try {
    // (…with the markup of a srcdoc document, which a traversal to it makes it of again)
    const srcdoc = dom.frameLoadingSrcdoc(nidOf(frameEl));
    hostObject.recordFrameNav(realm, url, srcdoc, frameNavHas(frameEl, FN_HISTORY_REPLACE));
  } catch (_) {}
}
// …and a frame's own navigation (a `src` change) committing, its response in: the document it leaves unloaded now —
// its realm disposed with it, or kept where the next document keeps its Window (`keepsWindow`: an initial about:blank's,
// bridge.entry.js `realmHooks.frameWindow`), its frames' realms gone all the same — false when a teardown handler removed
// the frame, nothing for the response to go into.
// (…in the order every commit takes, the host's too: `commitSteps` — unloaded, its controls' state taken by the entry it
// leaves as its handlers left it (browser.rb `frame_document_unloaded`, asked as the unload walk ends), then its realm
// let go of where the next document is made in another)
realmHooks.commitFrameNavigation = (frameEl, keepsWindow = false) => {
  setFrameNav(frameEl, FN_COMMIT_PENDING, false);
  const old = frameRealmOf(frameEl);
  if (old != null) {
    recordFrameHistory(frameEl, old);
    commitSteps({
      __proto__: null,
      unload: () => tearDown(old, keepsWindow ? TEARDOWN_WINDOW_KEPT : TEARDOWN_NAVIGATED),
      discard: () => { if (!keepsWindow) dom.setFrameRealm(nidOf(frameEl), -1); }
    });
  }
  return isConnected(frameEl);
};
// The steps a commit replaces its navigable's document in, run in the engine's one order (document_init.rs
// `COMMIT_ORDER`, as browser.rb `commit_steps` runs the host's): `steps` this commit's by name, one it has none of absent.
let commitOrder = null;
function commitSteps(steps) {
  commitOrder ??= dom.documentCommitOrder();
  for (let i = 0, order = commitOrder; i < order.length; i++) {
    const step = steps[order[i]];
    if (step !== undefined) step();
  }
}
hostSteps.tearDownFrameDocument = (realm, keepsWindow) => {
  const container = dom.frameContainer(realm);
  tearDown(realm, keepsWindow ? TEARDOWN_WINDOW_KEPT : TEARDOWN_NAVIGATED);
  return container != null && isConnected(container);
};

// …a frame's navigation going on past the steps HTML "navigate" runs at once: its document asked whether it may be
// unloaded where it still is to be (`FN_PROMPT_OWED`: one a script made was asked as it began, `mayUnloadFrame`) — in
// parallel with the task that began it, which has ended — false where a handler removed the frame, or the user
// declined to unload its document (HTML "navigate": aborted).
realmHooks.framePrompted = (frameEl) => {
  const realm = dom.frameNavAsks(nidOf(frameEl));
  if (realm < 0) return true;
  return mayUnloadFrame(realm);
};

// What a sandbox refuses a document, said so in Chrome's console words (measured): a new window its target would
// open, where it has no `allow-popups` (navigables.rs `auxiliary_refused` — of the document `el`, the link or the form,
// is in; of this realm's window for none, `open()`'s), the URL it would have loaded `url()`'s — and a form's
// submission, where it has no `allow-forms`.
export function popupRefused(target, el, url) {
  if (!dom.auxiliaryRefused(target, el ? nidOf(el) : null)) return false;
  logPopupRefused(url());
  return true;
}
export const logPopupRefused = (url) =>
  logError(`Blocked opening '${url}' in a new window because the request was made in a sandboxed frame whose 'allow-popups' permission is not set.`);
// …and one the pop-up blocker refuses (navigables.rs `popup_allowed`): a new window chosen with no transient activation.
export const logPopupBlocked = (url) =>
  logError(`Blocked opening '${url}' in a new window because the window that asked for it has no transient user activation (the pop-up blocker's rule, which the driver's \`popup_blocking: true\` turned on).`);
// …and a navigation of the page, or of a frame between it and this one, that a frame of another origin may not make
// (navigables.rs `origin_navigation_refused`), said so where nothing is thrown.
export const logAncestorRefused = (url) =>
  logError(`Blocked navigating a window above the frame at '${globalThis.location.href}' to '${url}': a frame of another origin may do that only as the user clicks or types in it.`);
// A form submission its document's sandbox refuses (no `allow-forms`), reported — and whether `form`'s is refused so.
export const logFormsRefused = (form) =>
  logError(`Blocked form submission to '${formActionURL(form, null)}' because the form's frame is sandboxed and the 'allow-forms' permission is not set.`);
export function formsRefused(form) {
  if (!sandboxed(SANDBOXED_FORMS, form)) return false;
  logFormsRefused(form);
  return true;
}
// The URL a form submits to: its submitter's or its own action, resolved (`submissionURL`).
export function formActionURL(form, submitter) {
  return submissionURL(form, dom.formSubmission(nidOf(form), submitter ? nidOf(submitter) : -1, '')[0]);
}
// Whether an `<a>` / `<area>` opening the browsing context `target` names keeps its opener — HTML "get an element's
// noopener", the engine's (token_list.rs `noopener`): not with `noopener` or `noreferrer`, nor for `_blank` without
// `opener`; a named target keeps it. Every click-activation path asks it (Element.click, a page's dispatchEvent, the UA
// click resolver), so they agree.
const anchorKeepsOpener = (anchor, target) => !dom.linkNoopener(attrsOf(anchor).rel ?? '', target);

// A hyperlink's navigation (`followHyperlink`) to `url`, the URL the engine parsed it to as it was followed, in `tgt`,
// the browsing context it opens in — its own `target`, or a new window's where the user asked for one: a fragment of its
// own navigable's document navigated to there (location_navigation.rs `navigateToFragment`); anything else goes where the engine routes
// it (navigables.rs `linkRoute`) — nowhere; the navigable a name chose, a frame's (one with no document yet made one now)
// or the one a frame's or a window's link names, navigated by this document as its location navigates it
// (`navigateFrom`, as `window.open` navigates one it chose); a new auxiliary window the host opens for a frame's or a
// window's link; or the page's, the pending-navigation intent the Ruby drain (or the click resolver) takes. Each
// under the referrer policy the link's `rel` / `referrerpolicy` sets, with the opener its noopener's answer leaves
// (`anchorKeepsOpener`; the Ruby side forces noopener for a cross-partition blob: target). The target is HTML "get an
// element's target": its own, else its document's `<base target>` (url_ops.rs).
function anchorActivateNavigate(anchor, abs, tgt) {
  // (…none of a navigable whose document is being unloaded, or asked whether it may be — a fragment's neither: HTML
  // "navigate" returns before it navigates to one — a teardown handler's click: navigables.rs `targetUnloading`)
  if (dom.targetUnloading(tgt)) return;
  // (…a URL with no fragment is none, asked first — the common cross-document link; a target choosing another navigable
  // — `_blank`, a named window, a frame's `_top` / `_parent` — never one, a top-level document's `_top` and `_parent`, and
  // its own name, itself: navigables.rs `targetsOwnNavigable`)
  if (stringIndexOf(abs, '#') !== -1 && dom.targetsOwnNavigable(tgt) && dom.navigateToFragment(abs, false)) return;
  const parts = dom.linkRoute(String(tgt ?? ''), nidOf(anchor), abs);
  const route = parts[0], at = parts[1], container = parts[2], activated = parts[3];
  const policy = dom.hyperlinkReferrerPolicy(nidOf(anchor));
  switch (route) {
    case 'none':
      return;
    case 'refused':
      logPopupRefused(abs);
      return;
    case 'blocked':
      logPopupBlocked(abs);
      return;
    case 'forbidden':
      logAncestorRefused(abs);
      return;
    case 'unbuilt':
    case 'frame':
    case 'navigate':
      navigateRoute(route, at, container, abs, policy);
      return;
    case 'auxiliary':
      // (…`activated` whether its window had transient activation, which choosing the new window consumed)
      // (…a `blob:` URL's blob taken NOW — HTML resolves the URL's blob URL entry as it parses it, and the page may revoke
      // it before the window's navigation — so its document still loads after a revoke: blob_urls.rs `navigationBlob`;
      // one of another isolate's the host's to resolve)
      hostObject.openAuxFromRealm({
        __proto__: null, url: abs, opener: anchorKeepsOpener(anchor, tgt), name: at, referrerPolicy: policy, realm: realmHooks.realmId(), activated,
        blob: dom.navigationBlob(abs)
      });
      return;
    case 'plan':
      // (…the navigable it opens in chosen now, by the engine — navigation_plan.rs `planNavigation`, which takes a
      // `blob:` URL's blob — and its referrer policy '' for the document's)
      if (dom.planNavigation(abs, at, policy) === true) hostSteps.queueNavigationTurn();
  }
}

// …the navigable of realm `at` navigated to `url` by this document — or, 'unbuilt', that of the frame `container` in realm
// `at`'s document, its first document made now: nowhere where none could be, past the nesting limit, deferred by an
// activating service worker.
function navigateRoute(route, at, container, url, policy = '') {
  if (route === 'unbuilt') {
    try { hooksOf(realmGlobalOf(at)).frameWindow(container); } catch (_) {}
    at = frameRealmOf(container);
  }
  if (at != null) engineOf(realmGlobalOf(at)).navigateFrom(url, dom.realmId, policy);
}

// The elements whose `click()` is dispatching its click (HTML's "click in progress flag").
const clicksInProgress = new InternalWeakSet();
// DOM dispatch's activation (dispatch.js), for a click whose activation target is `act` — the nearest element with
// activation behaviour on its path (event_path.rs `activation_target`) — however it was clicked: a script's `click()`
// or `dispatchEvent`, a user's. The engine's (activation.rs): before the click's listeners run, its legacy-pre-activation
// behaviour — a checkbox's indeterminate cleared and its checkedness toggled, a radio button checked — answering what
// undoes it (`[radio, wasChecked, wasIndeterminate, checkedBefore]`)…
export function legacyPreActivation(act) {
  const pre = dom.preActivate(act);
  if (pre !== undefined) engineWritten();
  return pre ?? null;
}
// …its legacy-canceled-activation behaviour where a listener canceled the click: the radio button its group had checked
// checked again, or the checkbox's checkedness and indeterminate as they were (a value a listener set reverted too)…
export function legacyCanceledActivation(act, pre) {
  reflectApply(dom.cancelActivation, dom, listConcat([act], pre));
  engineWritten();
}
// …and otherwise its activation behaviours, which the engine says apply (activation.rs `ACTIVATION_*`), each run (the
// click's state reset: a listener of what it fires may dispatch the click again) — whether that is all the click does, not
// passed on by a button or an input with nothing to do. `target` is what was clicked.
export function activationBehavior(act, event, target, pre) {
  const state = eventState(event);
  const activation = dom.activation(act, target, pre ? pre[1] : undefined);
  const steps = activation[0], form = activation[1], control = activation[2];
  // A checkbox's or a radio button's: `input` and `change`, where its checkedness changed — a connected one's only — and
  // a user's click an interaction with it, after which it matches `:user-invalid` / `:user-valid`.
  if (steps & ACTIVATION_CHECKABLE) {
    if (state.isTrusted) markUserValidity(act);
    if (steps & ACTIVATION_CHECKABLE_CHANGED) fireCheckableActivation(act);
    return true;
  }
  // (…an input whose activation shows a picker consuming the user's transient activation)
  if (steps & ACTIVATION_PICKER) dom.consumeActivation();
  // (…an image button's beginning with the coordinate its click selected, the event's offset — a pointer's, or a
  // page's click event's at its point (xhr/formdata/submitter-coordinate-value); a synthetic click selects none)
  if ((steps & ACTIVATION_IMAGE) && !state.noPoint) {
    const at = realmHooks.paddingEdgeOffset(act, state.clientX, state.clientY);
    selectCoordinate(act, mathRound(at.x), mathRound(at.y));
  }
  // A submit or reset button's: its form owner submitted (interactively) or reset, where it is connected and enabled;
  // a summary's: its details opened or closed; a command or popover invoker's that activated no form: its target's
  // command.
  if (steps & ACTIVATION_SUBMIT) submitForm(form, act, true, state.isTrusted);
  else if (steps & ACTIVATION_RESET) resetForm(form);
  if (steps & ACTIVATION_SUMMARY) toggleDetails(isDetails(act) ? act : parentOrHostOf(act));
  else if (steps & ACTIVATION_INVOKER) invokerActivation(act, target);
  // A label's, where the click was on it or on what of it is no interactive content: its labeled control focused and
  // clicked — a user's click's a user's, with the keys, the pointer, the point and the count they clicked with (Chrome:
  // an image button submits where in it that point is; Firefox focuses too), each the event's own, not a getter's.
  if (steps & ACTIVATION_LABEL) {
    focusAndShow(control, state.isTrusted === true && !state.noPoint);
    clickElement(control, state.isTrusted ? {
      ctrlKey:     state.ctrlKey,
      shiftKey:    state.shiftKey,
      altKey:      state.altKey,
      metaKey:     state.metaKey,
      detail:      state.detail,
      pointerId:   state.pointerId,
      pointerType: state.pointerType,
      isPrimary:   state.isPrimary,
      clientX:     state.clientX,
      clientY:     state.clientY,
      screenX:     state.screenX,
      screenY:     state.screenY
    } : null, true);
  }
  // A hyperlink's: its `href` followed — but not one in an editing host, which a click edits instead.
  if (steps & ACTIVATION_HYPERLINK) followHyperlink(act, state);
  return (steps & ACTIVATION_PASSES) === 0;
}
// HTML "follow the hyperlink" for a click — what it comes to the engine's (navigables.rs `followHyperlink`: nothing, a
// download planned, its `javascript:` URL's script to run here, or where it navigates): a `javascript:` URL's script run in
// another navigable through the window open steps, which run it there; anything else navigated — in a new window where the user held
// Control, Meta or Shift.
function followHyperlink(anchor, state) {
  // (…its node document's to follow, whichever realm's code clicked it: a link the parent made and moved into a frame's
  // document navigates the frame — Chrome — as a form's submission does: `recordFormSubmission`)
  const realm = foreignRealmOf(nodeDocumentOf(anchor));
  if (realm !== null) return realm.followHyperlink(anchor, state);
  // (…the navigation it begins the anchor's, to what a `navigation` tells of it)
  if (dom.navigationsMade[0] === 0) {
    followTo(anchor, state);
    return;
  }
  dom.navigationBy(nidOf(anchor), state.isTrusted);
  try { followTo(anchor, state); } finally { dom.navigationBy(); }
}
function followTo(anchor, state) {
  const follow = dom.followHyperlink(nidOf(anchor), state.isTrusted && (state.ctrlKey || state.metaKey || state.shiftKey));
  if (follow === undefined) return;
  const how = follow[0], url = follow[1], tgt = follow[2];
  if (how === 'open') realmHooks.windowOpenSteps(url, tgt, follow[3]);
  else anchorActivateNavigate(anchor, url, tgt);
}

// "Ensure details exclusivity": the open details elements of a name group (HTML §4.11.1: the details elements of a tree
// with the same non-empty `name`, at most one of them open) closed as the engine says (details.rs `detailsToClose`) — the
// rest of an opened one's group (`DETAILS_OPENED`), one given a name where its group has one open (`DETAILS_NAMED`), each
// open named one inserted where its group has one open (`DETAILS_INSERTED`) — each its `open` removed, whose change has
// steps of its own (the toggle task).
import { OPENED as DETAILS_OPENED, NAMED as DETAILS_NAMED, INSERTED as DETAILS_INSERTED } from './generated/engine/details.js';
import { BODY_REFUSED, BODY_NO_DOCUMENT_ELEMENT } from './generated/engine/document_members.js';
import { UNSET as UNSET_REGISTRY, TRACKING as TRACKING_REGISTRY } from './generated/engine/ce_reactions.js';
import { TEXT as EDIT_TEXT, LINE_BREAK as EDIT_LINE_BREAK, PARAGRAPH as EDIT_PARAGRAPH } from './generated/engine/editing_insert.js';
import { INVALID_NAME as INVALID_ATTRIBUTE_NAME, TRUST_ASKED } from './generated/engine/attributes.js';
import { TEARDOWN_NAVIGATED, TEARDOWN_WINDOW_KEPT, TEARDOWN_DESTROYED, TEARDOWN_DESTROYED_UNLOADED, TEARDOWN_HOST, TEARDOWN_CLOSING } from './generated/engine/unload_walks.js';
import { WINDOW_NAVIGABLES, WINDOW_IDS, WINDOW_OBJECTS } from './generated/engine/collections.js';
import { MARKUP_STREAMING, MARKUP_PARSER_SHIFT } from './generated/engine/document_lifecycle.js';
import { START as RANGE_START, END as RANGE_END, BOTH as RANGE_BOTH, POINT_DOCTYPE, POINT_PAST_LENGTH } from './generated/engine/ranges.js';
import { RANGE_TEXT_NOT_APPLICABLE, RANGE_TEXT_INDEX } from './generated/engine/text_selection.js';
function ensureDetailsExclusivity(nodes, how) {
  for (let i = 0, list = dom.detailsToClose(nodes, how); i < list.length; i++) removeAttribute(list[i], 'open');
}
const isDetails = (el) => isHtml(el, 'details');
const isDialog = (el) => isHtml(el, 'dialog');
// A parser's insertion steps for a node it inserts — the engine built them, and closed the details elements of a name
// group but the first open in tree order itself (html_parse.rs `close_details`).
function parserInsertionSteps(node) {
  parserAutofocusStep(node);
  if (formNamingCustoms && nodeTypeOf(node) === NODE_ELEMENT && attrsOf(node).id != null) idsChanged(node);
}
// A details element opened or closed: its `open` attribute, whose change queues its `toggle`.
export function toggleDetails(details) {
  if (attrsOf(details).open != null) removeAttribute(details, 'open');
  else setAttribute(details, 'open', '');
}
// HTML "ancestor revealing algorithm": what hides the target of a fragment, `hiding` as the engine found it
// (document_scroll.rs `hiding_ancestors`: `[element, whether a closed details, …]`), revealed in turn — up to the first
// that a `beforematch` or a `toggle` handler, or what was revealed before it, removed or revealed itself.
hostSteps.revealAncestors = (hiding) => {
  for (let i = 0; i < hiding.length; i += 2) {
    const el = hiding[i];
    if (!isConnected(el)) return;
    if (hiding[i + 1]) {
      if (attrsOf(el).open != null) return;
      setAttribute(el, 'open', '');
      continue;
    }
    if (!hiddenUntilFound(el)) return;
    fireEvent(el, new Event('beforematch', { __proto__: null, bubbles: true }));
    if (!isConnected(el) || !hiddenUntilFound(el)) return;
    removeAttribute(el, 'hidden');
  }
};
const hiddenUntilFound = (el) => asciiLower(String(attrsOf(el).hidden ?? '')) === 'until-found';
// The task that tells an element of `content-visibility: auto` it skips its contents from now on, or shows them
// (content_visibility.rs `tell`) — if it is in a document still.
hostSteps.fireContentVisibilityChange = realmMember('fireContentVisibilityChange', (el, skipped) => {
  if (!isConnected(el)) return;
  fireEvent(el, new ContentVisibilityAutoStateChangeEvent('contentvisibilityautostatechange', { __proto__: null, skipped }));
});
// Whether `doc` is fully active, as this realm sees it: its document, while its window is not one a navigation or a
// discard neutered (the engine's: navigables.rs `documentFullyActive`).
function fullyActive(doc) {
  return doc === globalThis.document && dom.documentFullyActive();
}
// …and of the images among `node`'s shadow-including inclusive descendants, now in a fully active document.
function updateImagesIn(node, flags = 0) {
  // (…the engine's to find: `imageElementsIn`)
  for (let i = 0, list = imageElementsIn(node); i < list.length; i++) { const img = list[i]; loadImageResource(img, flags); }
}
// DOM "clone a node" of `node` (`deep`), no attribute — the engine's, whole (cloning.rs `cloneTree`): a document's copy
// an object of its interface made for it, a shadow host's clonable shadow root with it
// (`NATIVE_REALM.cloneShadowRoot`), the bindings' share of each element's steps run after, and a select's options
// initialised as its children's insertion would — as the engine answers it (`[copy, source, copy, names, …]`). What a
// shadow root's attaching threw, thrown. (…`imported`: a clone another document is given, its images' data updated there)
function engineClone(node, deep, imported = false) {
  const document = nodeTypeOf(node) !== NODE_DOC ? undefined : isXMLDocumentObject(node) ? newXMLDocument() : isHTMLDocumentObject(node) ? newHTMLDocument() : new Document();
  const made = dom.cloneTree(node, deep, document);
  throwCloneException();
  // (…a cloned shadow tree's slots signaled as the engine assigned them: their `slotchange` at the next checkpoint)
  engineWritten();
  for (let i = 1; i < made.length; i += 3) {
    bindingsCloningSteps(made[i], made[i + 1], made[i + 2], imported);
    if (deep && isHtml(made[i + 1], 'select')) finalizeSelectOptions(made[i + 1], FINALIZE_CLONED);
  }
  return made;
}
NATIVE_REALM.updateImageData = loadImageResource;
NATIVE_REALM.recordFormSubmission = recordFormSubmission;
NATIVE_REALM.followHyperlink = followHyperlink;
// DOM "clone a node" of a shadow host whose shadow root is clonable, the engine's clone asking (cloning.rs
// `clone_shadow_root`): a shadow root attached to `copy` as the source's was — its mode, slot assignment, delegatesFocus,
// serializable and clonable, its declarative-ness, its registry, its `shadowrootadoptedstylesheets` as written (a
// serializable one's getHTML round-trips it), whether its internals have it; null where it is not clonable, the engine
// cloning its children into it — each read off the engine's flags, never the members a page may replace.
NATIVE_REALM.cloneShadowRoot = (source, copy) => {
  const src = shadowRootOf(source);
  if (!src || !shadowIs(src, SHADOW_CLONABLE)) return null;
  const sr = attachShadowRoot(copy, dom.shadowInit(src) & (SHADOW_CLOSED | SHADOW_MANUAL_SLOTS | SHADOW_CLONABLE | SHADOW_DELEGATES_FOCUS | SHADOW_SERIALIZABLE), undefined);
  // (…its declarative-ness, its `shadowrootadoptedstylesheets` and its availability to internals the engine copies:
  // cloning.rs `clone_shadow_root`)
  const registry = ceRegistryOf(src);
  if (registry !== undefined) setCeRegistryOf(sr, registry);   // declarative null / scoped travels with the clone
  if (dom.ceKeepNull(src)) dom.ceSetKeepNull(sr, true);
  return sr;
};
// …and what a clonable shadow root's attaching threw in the op that cloned last, thrown — once the bindings have finished
// what that op changed (cloning.rs `takeCloneException`).
function throwCloneException() {
  const thrown = dom.takeCloneException();
  if (thrown !== null) throw thrown[0];
}
// …and the custom elements among a clone's copies — `made`'s `[source, copy, names]` triples from `at` to `end`, every
// copy that may be one among them, in the order the engine made them — upgraded: DOM "clone a node" makes each with the
// synchronous custom elements flag unset, a definition found enqueuing its upgrade, which runs as the call returns —
// its constructor, an attributeChanged for each observed attribute copied, no connectedCallback (the clone is detached).
// By the registry of each — a DOMParser's document or a template's contents has none.
function upgradeCopies(made, at, end = made.length) {
  if (end <= at || !hasAnyCEDefinitions()) return;
  const copies = newList();
  for (let i = at; i < end; i += 3) listPush(copies, made[i + 1]);
  ceEnqueueUpgradesOf(copies);
}
// …and the cloning steps of a copy of `el` the engine made (cloning.rs) that are the bindings' share: an image's data,
// and the steps of the attributes `names` (undefined for none) the engine answers with — an event handler's content
// attribute activating the copy's own handler (`fromClone`: a cloned `<body>` / `<frameset>` leaves the window's alone),
// an open details element's toggle, an open dialog's opening, a name or id the named properties' (an element imported
// from another realm's document).
function bindingsCloningSteps(el, copy, names, imported = false) {
  // (…an image's source among them: "update the image data", inserted or not — Chrome loads a clone never inserted)
  if (!imported && hasImageRequest(copy)) loadImageResource(copy, IMAGE_MADE);
  if (names === undefined) return;
  const attrs = attrsOf(copy);
  for (let i = 0; i < names.length; i++) {
    const name = names[i];
    const value = attrs[name];
    if (stringStartsWith(name, 'on')) syncInlineEventHandler(copy, name, value, true);
    else appendedAttributeSteps(copy, name, value);
  }
}
// The attribute change steps an attribute APPENDED to a new element runs where no setter's handleAttributeChanges did —
// the parser's and a clone's: a details element's `open` queues its toggle, closed → open (Chrome fires it for a parsed
// `<details open>` and an open one's clone).
function appendedAttributeSteps(el, name, value) {
  // (…a name or id a named property of the window, the document or a form: its gates — a parser's, an XML parser's)
  if ((name === 'id' || name === 'name') && value) registerNamedAccess(el, name, value);
  // (…a media element's `src`: one created with it — the engine names it only on one — invokes its resource selection)
  if (name === 'src') mediaCreated(el);
  if (name === 'open' && isDialog(el)) dom.dialogSetupSteps(el);
  if (name === 'open' && isDetails(el)) dom.queueToggleTask(el, false, true);
}

// A form's submission — form.submit() / requestSubmit() / submit-button click activation / Enter + set("…\n") implicit
// submission, each through `runFormSubmit` — its request made and its navigation planned, for the host to make.
// `entryList` is the constructed entry list (the FormData that left, post-`formdata`), so `formdata` fires exactly once and
// a handler's append/delete is honoured. An interactive one (a submit button's default action, an implicit submission,
// not the `form.submit()` method) supersedes the form's last plan on another frame: the button's default submit to frame2
// cancels an onclick `form.submit()` to frame1 (form-double-submit), where one form submitted by its method into several
// frames navigates them all (form-double-submit-multiple-targets).
export function recordFormSubmission(form, submitter, entryList, fromSubmitMethod, byUser) {
  // (…its node document's to plan, whichever realm's code submitted it: a form the parent made and moved into a frame's
  // document navigates the frame, not the page — Chrome)
  const realm = foreignRealmOf(nodeDocumentOf(form));
  if (realm !== null) {
    realm.recordFormSubmission(form, submitter, entryList, fromSubmitMethod, byUser);
    return;
  }
  // (…asked of the document its `formdata` left it in, as of the one it was submitted in: Chrome and Firefox)
  if (formsRefused(form)) return;
  // (…its request made now, as HTML "submit" makes it before it plans the navigation: what the page does to the form
  // after — its values, its action, a move to another document — is no part of what it sends)
  const request = hostSteps.formSerialize(form, submitter || 0, entryList);
  // (…and what tells its `navigate` event of it as it navigates, where any document has a `navigation`: browser.rb
  // `submit_routed_form`)
  if (dom.navigationsMade[0] !== 0) request.navigation = keepSubmission(nidOf(submitter ?? form), formDataEntries(entryList), byUser);
  const planned = dom.planFormSubmission(nidOf(form), request, !fromSubmitMethod);
  // (…the page's own at the navigation turn too where its `navigation` is to be told: browser.rb `tell_planned_submission`)
  // (…its task first, where its document lets its container's document load: `letContainerLoad`)
  if (planned === FORM_PLANNED_OWN) realmHooks.queueLoadTask(realmHooks.letContainerLoad);
  if (planned === FORM_PLANNED_TURN || planned === FORM_PLANNED_OWN) queueSubmission();
  else if (planned === FORM_PLANNED && request.navigation !== undefined) hostSteps.queueNavigationTurn();
  else if (planned === FORM_POPUP_REFUSED) logPopupRefused(request.action);
  else if (planned === FORM_POPUP_BLOCKED) logPopupBlocked(request.action);
  else if (planned === FORM_FORBIDDEN) logAncestorRefused(request.action);
  else if (planned === FORM_NEW_WINDOW) submitIntoNewWindow(request);
  else if (planned === FORM_JAVASCRIPT) {
    const parts = dom.linkRoute(request.target ?? '', nidOf(form), request.action);
    navigateRoute(parts[0], parts[0] === 'plan' ? dom.realmId : parts[1], parts[2], request.action);
    // (…a submission planned before it dropped, for whose sake a load may wait)
    hostSteps.navigationsTaken();
  }
}
// …into the new window its target chose: made by the host now, as a hyperlink's is as it is followed
// (`anchorActivateNavigate`) — one of this isolate, its realm answered, navigated by the submission planned in its own
// plan, which the event loop's navigation turn takes; one without its opener a Browser of its own, which the host has
// navigate itself.
function submitIntoNewWindow(request) {
  const realm = hostObject.openFormWindow(request, realmHooks.realmId());
  if (typeof realm !== 'number') return;
  dom.planWindowSubmission(realm, request);
  queueSubmission();
}
// …its task queued (HTML "plan to navigate"), which its Referer is taken in, and the host's turn to make its navigation.
function queueSubmission() {
  realmHooks.setTimeout(settleSubmissions);
  hostSteps.queueNavigationTurn();
}
const settleSubmissions = () => dom.settleSubmissions();

// "Handle attribute changes", the bindings' share of it, for each change (`changeAttribute`'s answer) — the writer's box
// and its subtree marked to be laid out anew and the generations moved as the engine made it (attributes.rs
// `attr_write`), what else the write restyles (a `body.os-pc .os-host` under it, the `.c` of a `.c:has(.flag)` above
// it) the style engine marking as it restyles them (dom.rs `note_restyled`): the realms' observations asked for, the
// backup element queue's microtask queued where the reaction went there, and the attribute change steps the engine
// answers. The reaction RUNS as the [CEReactions] call that caused it returns, after every step — a callback sees the
// handler installed, the selectedness set, the value migrated — and even when a step throws; a write a step makes
// itself (the type change's `value`) is part of the same call, so its reaction runs behind the one that caused it.
function attributeChanged(el, made) {
  const steps = made[0];
  if (steps & STEP_REMOVED) detachAttrNode(el, made[1], made[2]);
  engineWritten();
  if (steps & STEP_BACKUP) queueBackupReactions();
  if ((steps & ~(STEP_REMOVED | STEP_BACKUP)) !== 0) {
    attributeChangeSteps(el, steps, made[3], made[2], steps & STEP_REMOVED ? null : attrsOf(el)[made[1]]);
  }
}
function attributeChangeSteps(el, steps, n, old, next) {
  // A change to the attribute that sources an image element's bitmap (an <img>'s src, an SVG <image>'s href /
  // xlink:href, a <video>'s poster) re-fetches + decodes the new resource; removing it discards the current request (resets
  // intrinsic size + bitmap), and for an SVG <image> lets a remaining xlink:href fallback take over.
  if (steps & STEP_IMAGE) loadImageResource(el);
  // A `src` (an SVG one's `href`) set on a <script> that had none prepares it (an empty one inserted first, its source
  // assigned after).
  if (steps & STEP_SCRIPT) realmHooks.prepareScript(el);
  if (steps & STEP_SHEET) sheetAttrChanged(el, n, next, (steps & STEP_LINK_RESOURCE) !== 0);
  // A name/id becomes a named property — gate the form / window / document named-access lookups for this value (the
  // exotic objects resolve existence + value live; see registerNamedAccess).
  if (steps & STEP_NAMED) registerNamedAccess(el, n, next);
  // HTML canvas: its `width` or `height` set resets its bitmap (canvas.js `resetBitmap`).
  if (steps & STEP_CANVAS) resetBitmap(el);
  // A details element's `open` coming or going queues its toggle task (toggle_tasks.rs), and opening one closes the rest
  // of its name group; a new `name` closes it where its new group has one open already.
  if (steps & STEP_DETAILS) {
    dom.queueToggleTask(el, old != null, next !== null);
    if (next !== null) ensureDetailsExclusivity([el], DETAILS_OPENED);
  }
  if (steps & STEP_DETAILS_NAME) ensureDetailsExclusivity([el], DETAILS_NAMED);
  // HTML `selected` content-attribute change steps — the option's selectedness the engine's to set as it stores the
  // attribute (attributes.rs `STEP_SELECTED`) — and, where that changed it, its select's selectedness algorithm run.
  if (steps & STEP_SELECTED) optionSelectednessSet(el);
  // …as it is where a <select> becomes `multiple` or is no longer, or has another `size`, or an option is no longer disabled.
  if (steps & STEP_SELECTEDNESS) selectReconciled(selectChangedOf(el, n === 'multiple'));
  // …a frame's `marginwidth` / `marginheight` are its document body's margins: pushed into the frame's realm.
  if ((steps & STEP_FRAME_MARGINS) && frameRealmOf(el) != null) {
    try {
      const win = hostNamespace.contextGlobal(frameRealmOf(el));
      if (win) stepsOf(win).frameMarginsChanged(getAttribute(el, 'marginwidth'), getAttribute(el, 'marginheight'));
    } catch (e) {}
  }
  // A frame's src/srcdoc change navigates its nested document (setting `src` navigates even to the SAME value: Chrome fires
  // a fresh `load`), and so does removing either (HTML "process the iframe attributes": to the `src` a `srcdoc` gone
  // leaves, else to about:blank — Chrome's `load` again).
  // (…none while the frame's document is being unloaded: `navigationIgnored`; nor where its `src` is a document above it,
  // which HTML's shared attribute processing steps navigate nowhere before anything else happens — the document it has
  // asked nothing, a navigation under way left to go on — nor yet where lazy loading puts it off: frame_navigation.rs
  // `processFrameSrc`)
  if ((steps & STEP_FRAME_SRC) !== 0 && !navigationIgnored(frameRealmOf(el)) && dom.processFrameSrc(el) === SRC_NAVIGATES) {
    beginFrameNavigation(el);
  }
  // (…the load lazy loading put off)
  if (steps & STEP_LOADING) {
    if (isFrameElement(el)) resumeLazyFrame(el);
    else loadImageResource(el, IMAGE_RESUMED);
  }
  if (steps & STEP_MEDIA_SRC) mediaSrcChanged(el);
  // A `<use>`'s reference changed: its new URL fetched where the page has not (subresource_obtain.rs `fetchTimedResources`).
  if (steps & STEP_USE) dom.fetchTimedResources(nidOf(el), nidOf(nodeDocumentOf(el)), true, obtainHost());
  // An `<embed>`'s or an `<object>`'s resource may be another: its processing runs again (bridge.entry.js).
  if (steps & STEP_PLUGIN) realmHooks.processPlugin(el);
  // (…a `<picture>`'s `<source>` changing what selects its images: attributes.rs `STEP_PICTURE_SOURCE`)
  if (steps & STEP_PICTURE_SOURCE) updatePictureImages();
  // An event-handler content attribute (`onclick="…"`) activates the element's handler as a registered listener (and
  // removing it clears the handler); a body's or frameset's forwarded ones drive the Window's (event_handlers.rs).
  if (steps & STEP_HANDLER) syncInlineEventHandler(el, n, next);
  // Form-associated custom element reactions: `form` re-points the owner, `disabled` (on the element or a <fieldset>)
  // flips the disabled state, `id` on a <form> re-points its references (resetFormAssociatedOwnersForAttr).
  if (steps & STEP_FORM_OWNER) resetFormAssociatedOwnersForAttr(el, n);
  // …and an input become a file input has its selected files emptied (HTML: its value set to '').
  if (steps & STEP_FILES) setSelectedFiles(el, newList());
  // HTML `popover` attribute change steps: a showing popover whose attribute's state changed hidden.
  if (steps & STEP_POPOVER) dom.popoverAttributeChanged(el);
}

// The navigation a frame's attributes give it (HTML "process the iframe attributes"), begun: what it makes of the frame's
// session history, the engine's to say (frame_navigation.rs `frameAttributesNavigate`) — none at all for a fragment of its
// document, navigated to at once in it (HTML "navigate"), its `load` a task's where the engine has it fire: an entry it adds or replaces as it commits, snapshotting the
// OUTGOING document, so history.go(-1) can traverse back to it.
// (…in the realm of the document the frame is in, whichever's code wrote the attribute: its `load` is what it holds)
function beginFrameNavigation(el) {
  const inside = documentRealmOf(el);
  if (inside !== null) {
    inRealm(inside, 'beginFrameNavigation', el);
    return;
  }
  const realm = frameRealmOf(el), asked = dom.frameAttributesNavigate(el), handling = asked[0], entryUrl = asked[1];
  if (handling === ATTR_NAV_FRAGMENT) {
    stepsOf(realmGlobalOf(realm)).fragmentNavigate(entryUrl, false, false, realmHooks.realmId());
    if (asked[2] !== '') realmHooks.queueNavigationTask(() => { if (isConnected(el)) fireEvent(el, new Event('load')); }, 0);
  } else if (handling === ATTR_NAV_NO_ENTRY || dom.navigationsMade[0] === 0
      || dom.navigationFire(realm, asked[2], entryUrl)) {
    navigateByAttributes(el, handling === ATTR_NAV_REPLACE, handling === ATTR_NAV_NO_ENTRY ? null : entryUrl);
  }
}

// The navigation lazy loading put off, begun: that of its insertion as it would have been there (`onFrameInserted`), any other as
// its attributes' (frame_navigation.rs `lazyFrameResumes`).
function resumeLazyFrame(el) {
  const how = dom.lazyFrameResumes(nidOf(el));
  if (how === LAZY_INITIAL) realmHooks.onFrameInserted(el);
  else if (how === LAZY_ATTRIBUTES) beginFrameNavigation(el);
}

// The insertion steps of an open named details element, which closes the rest of its group, and of an autofocus
// candidate, for inserted nodes. (A checked radio's, which unchecks the rest of its group, are the engine's: it runs them
// as it inserts — element_state.rs `radio_insertion_steps`.)
function insertionSteps(nodes) {
  ensureDetailsExclusivity(nodes, DETAILS_INSERTED);
  autofocusInsertionSteps(nodes);
}
// A text control's `change` waits for its blur, and fires there only where the user edited it since it was focused and
// its value is another — the engine's (change_on_blur.rs: armed as it is focused, `change_armed`; edited as the user edits
// it, `changeEdited`). A script's write to the value never counts as an edit.
function commitChangeOnBlur(el) {
  if (el && dom.changeCommit(nidOf(el), false)) {
    markUserValidity(el);
    fireEvent(el, new Event('change', { __proto__: null, bubbles: true, cancelable: false }));
  }
}
// …and implicit form submission (Enter in a text field) commits it WITHOUT the blur: `change` before `submit`, the field
// keeping focus (Chrome), its value now what a later blur compares against.
export function commitChangeKeepingFocus(el) {
  if (el && dom.changeCommit(nidOf(el), true)) {
    markUserValidity(el);
    fireEvent(el, new Event('change', { __proto__: null, bubbles: true, cancelable: false }));
  }
}
// A form control's `autocomplete`: its autofill detail tokens, the engine's (reflect.rs `autofill`).
export const autofillOf = (control) => dom.autofill(nidOf(control));

// An `<iframe>`'s / a `<frame>`'s — an `<object>`'s, an `<embed>`'s that shows a document — nested browsing context's window — a realm of its own (`realmHooks.frameWindow`),
// answered as THIS realm's WindowProxy for it.
export function frameContentWindow(frame) {
  // A frame has no browsing context (contentWindow null) when it isn't
  // connected, or while a connect walk is in progress and the frame's OWN
  // post-insertion step (connectOneElement, which sets FN_CONTEXT_READY
  // in tree order) hasn't run yet. So a `<script>` inserted atomically BEFORE
  // an `<iframe>` in the same appendChild (div / DocumentFragment / append()
  // multi-arg) runs mid-walk and sees null, while a script AFTER it sees the
  // live window. OUTSIDE any connect walk a connected frame is always ready —
  // direct-splice inserts (innerHTML / DSD), which run no sibling scripts and
  // bypass the connect walk, are unaffected.
  // (dom/nodes/insertion-removing-steps/Node-appendChild-script-and-iframe.html)
  if (!isConnected(frame)) return null;
  if (inConnectWalk() && !frameNavHas(frame, FN_CONTEXT_READY) && !isPluginElement(frame)) return null;
  const w = realmHooks.frameWindow ? realmHooks.frameWindow(frame) : null;
  if (!w) return w;
  // Return THIS realm's WindowProxy for the frame, not the raw child global, so
  // `contentWindow === e.source` (from a message it sends) and cross-realm
  // postMessage attributes the sender. Falls back to raw if no proxy can be made.
  const realm = realmHooks.frameWindowProxyFor ? realmOfGlobal(w) : null;
  if (realm !== null) {
    try { return realmHooks.frameWindowProxyFor(realm) || w; } catch (_) {}
  }
  return w;
}
// …and the next document of a frame of this realm's document between two of them — its last one realm `realm`'s —
// made as a WindowProxy of it is used (navigables.rs `parked`): its window, the one a `contentWindow` read makes.
// One whose next document is made nowhere — its build failed — is given up on:
// made no more as it is used, the WindowProxies of it dropped.
realmHooks.makeParkedFrame = (realm) => {
  const frame = dom.parkedNavigable(realm);
  if (!frame) return;
  frameContentWindow(frame);
  if (dom.parkedNavigable(realm) == null) return;
  dom.unparkNavigable(realm);
  if (hostObject.windowProxiesGone) hostObject.windowProxiesGone(realm);
};
// …the SVG document an element embeds (HTML `getSVGDocument()`): its content document, where that is an SVG image's.
export function embeddedSVGDocument(el) {
  const doc = frameContentDocument(el);
  return doc !== null && contentTypeOf(doc) === 'image/svg+xml' ? doc : null;
}
export function frameContentDocument(frame) {
  const w = frameContentWindow(frame);
  if (!w) return null;
  // HTML "the content document": a frame's document is only reachable when its origin is same origin-domain with its
  // container's node document's — THIS realm's — a cross-origin frame's `contentDocument` null (its WindowProxy stays
  // accessible via `contentWindow`). Compare the frame's document origin — its raw child global's realm's, not the
  // WindowProxy's — against this realm's, by their keys and domains (engine.js `isSameOriginDomainWindow`): an opaque
  // origin same with the windows that share it alone (a child that inherited it), never with another opaque one,
  // whatever both serialize to. Fail CLOSED if the origin can't be read.
  const raw = realmHooks.frameWindow ? realmHooks.frameWindow(frame) : null;
  if (raw && !isSameOriginDomainWindow(raw)) return null;
  return w.document;
}

// A sheet owner's CSSStyleSheet, made in this realm (`sheetOfOwner` asks the realm the owner is in)…
NATIVE_REALM.sheetOf = (owner) => {
  if (nodeTypeOf(owner) === NODE_PI) return piSheet(owner);
  return tagOf(owner) === 'link' ? linkElementSheet(owner) : styleElementSheet(owner);
};
// …the owner's CSSStyleSheet of the engine sheet `made` (cascade.js `ownerSheet`, `fetchedSheet`), made in THIS realm,
// whose sheet store `made`'s id is of — not by a method of the owner's, which an owner adopted from another realm runs
// in its old one, whose store holds another sheet by that id: the one it has while that is the same sheet, a new one
// once it was made again.
function ownerSheetView(owner, made, fields) {
  const had = ownerSheetOf(owner);
  if (had !== null && slotsOf(had, 'CSSStyleSheet').id === made.id && rareDataOf(owner).sheetRev === made.rev) return had;
  dropSheet(owner);
  const rare = rareDataOf(owner, true);
  rare.sheet = ownedStyleSheet(made.id, owner, fields);
  rare.sheetRev = made.rev;
  dom.ownerSheetShown(nidOf(owner));
  return rare.sheet;
}
// …a connected `<style>`'s (CSSOM): a view of the style engine's sheet of its block (cascade.js `ownerSheet`), which
// follows the block's text — so an earlier-inserted script observes a later-inserted `<style>` already applied.
// Disconnected, or its block refused by its document's content security policy → null.
function styleElementSheet(style) {
  if (!isConnected(style) || !styleElementIsCss(style)) return dropSheet(style);
  const made = ownerSheet(style);
  return made ? ownerSheetView(style, made, { media: attrsOf(style).media || '' }) : dropSheet(style);
}

// …a connected `<link rel=stylesheet>`'s (CSSOM `LinkStyle.sheet`): its loaded sheet — the resource
// fetch is synchronous, so the sheet is there as soon as the link is connected (an earlier script observes it). A
// `<link disabled>` obtains none (HTML): it is absent from document.styleSheets and contributes nothing to the cascade —
// the disabling `setAttribute` orphaned any sheet it had. Disconnected → null; failed — a network error, a status not ok, a
// type not text/css — an empty one (sheet_feed.rs `fetched_sheet`). One object for as long as the owner's engine sheet is
// the same one.
function linkElementSheet(link) {
  const href = attrsOf(link).href;
  if (!isConnected(link) || !(linkTypesOf(attrsOf(link).rel) & LINK_STYLESHEET) || !href || attrsOf(link).disabled != null) return dropSheet(link);
  const made = fetchedSheet(link);
  return made ? ownerSheetView(link, made, { href: resolveURLValue(link, href) ?? href, media: attrsOf(link).media || '' }) : dropSheet(link);
}

// Constraint validation (HTML §4.10.20), the listed elements' members: the constraints a control suffers from are the
// arena's (validity.rs — valueMissing by the radio group, the placeholder label option, mutability; pattern compiled
// with `v`; the email and url grammars; tooLong / tooShort after a user edit; range and step, a reversed range
// included; badInput; customError), read through a live ValidityState, the same object every time.
// (…a control's, or a form-associated custom element's, its internals' `validity`)
const validityOf = sameObject('validity', (el) => validityStateOf(() => validityFlagsObject(validityFlagsOf(el))));
export const constraintValidationMembers = {
  get_validity: validityOf,
  // (…none for a control barred from validation (willValidate false), else its custom one or the user agent's: validity.rs
  // `validation_message`)
  get_validationMessage: (control) => validationMessageOf(control),
  // (…a candidate for constraint validation, validity.rs `will_validate`: a submittable control of a validating kind,
  // not actually disabled, not readonly, not in a `<datalist>`)
  get_willValidate: (control) => willValidateOf(control),
  checkValidity: realmMember('checkValidity', checkValidityOf),
  reportValidity: realmMember('reportValidity', reportValidityOf),
  // (…a custom error flips `:valid` / `:invalid`, dynamic pseudo-classes: the engine's write moves the style state)
  setCustomValidity(control, message) {
    setCustomValidityOf(control, message === '' ? 0 : CUSTOM_ERROR, message);
  }
};
// Whether `el` is a candidate for constraint validation that suffers from a constraint (a form-associated custom element
// by the flags its internals were given)…
const suffersConstraintFailure = (el) => willValidateOf(el) && validityFlagsOf(el) !== 0;
// …and `checkValidity()`'s steps: such a one fires a cancelable, non-bubbling `invalid` and answers false (Discourse's
// form-template-validation listens for it to populate its errors)…
function checkValidityOf(el) {
  if (!suffersConstraintFailure(el)) return true;
  fireEvent(el, new Event('invalid', { __proto__: null, bubbles: false, cancelable: true }));
  return false;
}
// …and `reportValidity()`'s: the problem then reported where its `invalid` was not canceled — the element takes focus,
// or a form-associated custom element's validation anchor, the one its internals' `setValidity` named (Chrome 155 and
// Firefox; the user agent's error tooltip is not rendered).
function reportValidityOf(el) {
  if (!suffersConstraintFailure(el)) return true;
  if (fireEvent(el, new Event('invalid', { __proto__: null, bubbles: false, cancelable: true }))) reportProblem(el);
  return false;
}
const reportProblem = (el) => focusAndShow(rareDataOf(el)?.validationAnchor ?? el);
// HTML "statically validate the constraints" of a form: each of its controls that suffers from a constraint fired a
// cancelable, non-bubbling `invalid`, and those whose event was not canceled answered (the unhandled ones), or null where
// none suffers (a positive result). Each is judged as its turn comes, an earlier one's handler having had its say — filled
// in, disabled or made read-only by it, fired none; made required by it, fired one — as Chrome 159 and Firefox 162 both judge
// them, where the text collects the "invalid controls" first. (…the form's as it began: one a handler removes or moves away
// has its turn, as the text and Firefox have it)
function staticallyValidate(form) {
  // (…its controls, not `form.elements`, which a control named so shadows)
  let positive = true;
  const unhandled = listFilter(formControlElements(form), (el) => {
    if (!suffersConstraintFailure(el)) return false;
    positive = false;
    return fireEvent(el, new Event('invalid', { __proto__: null, bubbles: false, cancelable: true }));
  });
  return positive ? null : unhandled;
}
// …a form's checkValidity(): whether that is positive…
export const formCheckValidity = (form) => staticallyValidate(form) === null;
// …and "interactively validate the constraints" (its reportValidity(), a submission's): the problem reported at the first
// unhandled control, as its own reportValidity() reports it.
export function formReportValidity(form) {
  const unhandled = staticallyValidate(form);
  if (unhandled === null) return true;
  if (unhandled.length !== 0) reportProblem(unhandled[0]);
  return false;
}

// Text-field selection (HTMLInputElement / HTMLTextAreaElement) — the engine's (text_selection.rs: where the selection
// APIs apply, the offsets clamped to the value, "set the selection range", `setRangeText()`). Here the errors those
// name, and what a change of the selection sends: a TRUSTED `select` (bubbles, not cancelable) on an element task —
// never synchronously: a caller reads the new offsets at once, `select` lands on the next task
// (textfieldselection/select-event.html) — and a selectionchange.
// (…the control's selection as `[start, end, direction, set]`, null where none applies)
const selectionOfControl = (control) => nidOf(control) == null ? null : dom.textSelection(nidOf(control), true);
// (…or, where none applies, a thrown InvalidStateError — naming the type state, as Chrome does)
const notApplicable = (control) => new DOMException(
  "The input element's type ('" + inputTypeState(control) + "') does not support selection.", 'InvalidStateError');
function requiredSelection(control) {
  const sel = selectionOfControl(control);
  if (sel === null) throw notApplicable(control);
  return sel;
}
// "Set the selection range" — the one point that changes the offsets and sends `select`; whatever a line-wise move left
// the caret with goes, the same offsets set again included (Chrome: End, `setSelectionRange` to where it is, Home goes
// to the next line's start).
function setSelectionRange(control, start, end, direction) {
  forgetCaretMove();
  if (dom.setTextSelection(nidOf(control), start, end, direction)) textSelectionChanged(control, true);
}
// …and what a changed selection sends: its `selectionchange`, and its `select` — which the user's caret (`selects` false)
// sends none of.
export function textSelectionChanged(control, selects) {
  if (selects) {
    queueTask(() => fireSelect(control), 0);
  }
  realmHooks.scheduleSelectionChange(control);
}
// `setRangeText(replacement, start, end, selectMode)`: the value the engine makes of it, written as the live value (it
// sets the dirty value flag, so `defaultValue` and a form reset keep the default; a programmatic edit, it never makes a
// focused control fire `change` on blur), and then the selection it says. Redmine's list-autofill controller calls it
// with `'start'` to remove a list marker when Enter is pressed on an empty item.
function setRangeText(control, replacement, start, end, selectMode) {
  const answer = dom.rangeTextEdit(nidOf(control), String(replacement), start, end, selectMode);
  if (answer === RANGE_TEXT_NOT_APPLICABLE) throw notApplicable(control);
  if (answer === RANGE_TEXT_INDEX) throw new DOMException('The index is not in the allowed range.', 'IndexSizeError');
  setControlLiveValue(control, answer[0]);
  setSelectionRange(control, answer[1], answer[2], answer[3]);
}
export const textFieldSelectionMembers = {
  get_selectionStart(control) {
    const sel = selectionOfControl(control);
    return sel === null ? null : sel[0];
  },
  set_selectionStart(control, v) {
    const parts = requiredSelection(control), end = parts[1], direction = parts[2];
    setSelectionRange(control, v, mathMax(end, v), direction);
  },
  get_selectionEnd(control) {
    const sel = selectionOfControl(control);
    return sel === null ? null : sel[1];
  },
  set_selectionEnd(control, v) {
    const parts = requiredSelection(control), start = parts[0], direction = parts[2];
    setSelectionRange(control, start, v, direction);
  },
  get_selectionDirection(control) {
    const sel = selectionOfControl(control);
    return sel === null ? null : sel[2];
  },
  set_selectionDirection(control, v) {
    const pair = requiredSelection(control), start = pair[0], end = pair[1];
    setSelectionRange(control, start, end, String(v));
  },
  setSelectionRange(control, start, end, direction) {
    requiredSelection(control);
    setSelectionRange(control, start, end, direction);
  },
  // (…its overloads: the replacement over the selection, or over a range with a selection mode)
  setRangeText_replacement: (control, replacement) => setRangeText(control, replacement),
  setRangeText_replacement_start_end_selectionMode: (control, replacement, start, end, selectMode) =>
    setRangeText(control, replacement, start, end, selectMode),
  select: selectAllText
};
// "selectAll" — execCommand's and Ctrl+A's — of `node` (null: the page) in `doc`, as the engine answers it
// (editing_commands.rs `selectAllTarget`, `selectAllWhat`): a cancelable `selectstart` at the element it names, then —
// none canceled — what it says to select, of what the listener left.
export function selectEverything(doc, node) {
  const asked = dom.selectAllTarget(nidOf(doc), node === null ? -1 : nidOf(node), realmHooks.selectionState(doc));
  const target = asked[0], subject = asked[1];
  if (target !== null) {
    let canceled = false;
    try {
      canceled = !fireEvent(target, new Event('selectstart', { __proto__: null, bubbles: true, cancelable: true }));
    } catch (_) {}
    if (canceled) return;
  }
  const active = focusedElementOf(doc);
  const what = dom.selectAllWhat(nidOf(doc), subject === null ? -1 : nidOf(subject), active ? nidOf(active) : -1), selected = what[1];
  switch (what[0]) {
    case SELECT_ALL_TEXT: selectAllText(selected); break;
    case SELECT_ALL_CONTENTS: realmHooks.select(selected, 0, selected, childCountOf(selected, false), doc); break;
    case SELECT_ALL_EMPTIED: realmHooks.collapseSelection(null, 0, doc); break;
  }
}
// HTML "select()": select all the text — of an email field too, whose selection offsets read null (Chrome) — and focus
// it, as browsers do. Over the RAW value: an email field's typed " foo@bar " is selected whole, though its `.value` is
// "foo@bar"; a clean <textarea>'s is its child text. (…and Ctrl+A's in a text control: form-fields.js)
export function selectAllText(control) {
  if (nidOf(control) == null || !dom.selectionApplies(nidOf(control), true)) return;
  focusElement(control);
  setSelectionRange(control, 0, String(controlLiveValue(control)).length, 'forward');
}

// A text control's (a value-mode input's, a textarea's) `value` set: its live value — the dirty value flag set, the
// `value` attribute / child text (its default) left as it is, so `defaultValue` keeps reporting it and `<form>.reset()`
// restores it — sanitized by its type for an input, its newlines normalized (CRLF / CR → LF) for a textarea. A
// programmatic set is no user edit: tooLong / tooShort stop suffering, and it makes no `change` on blur. Only where the
// value CHANGES does the text entry cursor move to its end (HTML "set the value"); the same value leaves the selection
// and fires no `select`. (That runs for every text control: the caret matters for a non-selectable type too — a number
// field's typing position; a stale offset surfacing once the type becomes selectable is `set type`'s to reset.) `old`
// its value before — an input's `value` getter's (html-input.js), a textarea's its live value.
export function setTextControlValue(control, value, old = controlLiveValue(control)) {
  const next = sanitizedValueOf(control, tagOf(control) === 'input' ? inputTypeState(control) : 'textarea', value);
  setControlLiveValue(control, next);
  setStateBit(control, STATE_DIRTY_BY_USER, false);
  if (next !== old) moveTextEntryCursor(control, next.length);
}

// `showPicker()` — we have no native picker UI, a customizable select's alone (pickers.rs), but the observable contract is
// the precondition checks, the engine's (user_activation.rs `showPickerRefusal`): an InvalidStateError where the control is
// not mutable (disabled, or readonly on a type readonly applies to), a SecurityError where its document is cross-origin
// with the top-level one (a file or a colour input exempt), a NotAllowedError without transient user activation, which a
// successful call consumes, and a NotSupportedError of a select not being rendered.
export function showPickerSteps(control) {
  const iface = tagOf(control) === 'select' ? 'HTMLSelectElement' : 'HTMLInputElement';
  const refusal = dom.showPickerRefusal(control);
  if (refusal === 0) return dom.openPicker(control);
  const pair = PICKER_REFUSALS[refusal], message = pair[0], name = pair[1];
  throw new DOMException(`Failed to execute 'showPicker' on '${iface}': ${stringReplaceAll(message, '%', iface)}`, name);
}
const PICKER_REFUSALS = [
  null,
  ['The element is disabled.', 'InvalidStateError'],
  ['The input element is read-only.', 'InvalidStateError'],
  ['%::showPicker() called from cross-origin iframe.', 'SecurityError'],
  ['%::showPicker() requires a user gesture.', 'NotAllowedError'],
  ['The element is not being rendered.', 'NotSupportedError']
];

// A template's contents: an inert DocumentFragment, made on first use for one the parser did not fill — its node
// document the template's document's associated INERT TEMPLATE DOCUMENT, a real separate Document, so inserting a node
// into it is a cross-document adopt (adoptedCallback fires) and `content.ownerDocument !== document` as in browsers.
export function templateContent(template) {
  if (!templateContentsOf(template)) {
    const content = nodeMadeFor(dom.inertTemplateDocument(nodeDocumentOf(template)), NODE_FRAGMENT, undefined, template);
    setCeRegistryOf(content, TRACKING_NULL);
    // …kept beside the template, in its tree's arena — another realm's, for one in a frame's document — and linked
    // there: a fragment with a host, which the template serializes.
    registerBeside(content, template);
    setTemplateContentOf(template, content);
  }
  return templateContentsOf(template);
}

// A labelable control's `labels`: one live NodeList, empty while the control is not labelable (an input toggled to
// `type=hidden`) — when the member itself is null, the list kept for when it is again.
const labelListOf = sameObject('labels', (control) => liveNodeList(() => labelsFor(control)));
export function labelsOf(control) {
  return isLabelableControl(control) ? labelListOf(control) : null;
}

// A new element object, made by NodeBase as if constructed by `newTarget` (its prototype that one's): `tag` its name,
// `ns` / `localName` / `prefix` an HTML element named `tag` lowercased unless given; `made` the custom element definition
// it is constructed by (HTML's HTML element constructor), whose `registry` is set on it, where it is one.
function elementObject(newTarget, tag, ns = HTML_NS, localName = undefined, prefix = null, made = undefined, registry = undefined) {
  // Its name, its identity's (node-identity.js): the tag ASCII-lowercased, as `createElement` and the parser lowercase
  // a name (`<x-Ä>` stays `x-Ä`) — what the matcher and the cascade compare — and its local name as given.
  const lower = asciiLower(String(tag || ''));
  if (localName === undefined) localName = lower;
  const self = namedNodeObject(newTarget, NODE_ELEMENT, ns, prefix, localName, lower);
  // (…its registry set before the constructor runs, which reads it as `this.customElementRegistry`)
  if (registry !== undefined) setCeRegistryOf(self, registry);
  // Its native arena node, made NOW, so its attribute store is the arena's from construction (`attrsOf`, the
  // attrsView over it) — no JS object ever backs a rendered element's attributes.
  registerNativeElement(self, localName, ns, prefix);
  // A custom element its constructor makes — a direct `new MyCE()`, or the one "create an element" constructs
  // synchronously — has the current global object's associated Document its node document as the constructor runs
  // (HTML's HTMLElement constructor steps: what it attaches a shadow root to and appends into is in a document), and
  // is "custom" from here, its constructor running on (what it attaches is available to its internals).
  if (made !== undefined) {
    if (globalThis.document) setNodeDocumentOf(self, globalThis.document);
    if (made.localName !== made.name) setIsValue(self, made.name);
    becomeCustom(self, made);
  }
  // A `<form>` and a `<select>` are legacy platform objects (Web IDL §3.9: a form's controls by index and by name, a
  // select's options by index), the Proxy `legacyElementObjects` makes of the element — the element everywhere
  // (returned here), so identity holds, a customized built-in's too, whose own class prototype the target keeps.
  if (ns === HTML_NS && (localName === 'form' || localName === 'select')) return legacyElementObject(self, legacyElementObjects[localName]);
  return self;
}
// (…the NewTarget an element made with a given prototype is constructed by: a function of no interface's whose
// `prototype` it is — one per prototype, so V8 keeps the map it derives for each, as it does a class's own)
const prototypeCarriers = new InternalWeakMap();
function carrierOf(prototype) {
  let carrier = prototypeCarriers.get(prototype);
  if (carrier === undefined) {
    carrier = function () {};
    carrier.prototype = prototype;
    prototypeCarriers.set(prototype, carrier);
  }
  return carrier;
}

// HTML's HTML element constructor steps — the constructor of every element interface its IDL says [HTMLConstructor] of
// (gen_bindings.mjs `elementClass`): `active` the interface whose constructor runs (the active function object),
// `newTarget` the class a page's `new`, its `super()` or an upgrade constructs. `accepts(active, definition)` whether
// the interface is the element interface of the definition's element (steps 4–6: HTMLElement an autonomous one's, a
// customized built-in's the interface of the element it extends), `prototypeIn(global, active)` the interface
// prototype object of the realm whose global `global` is, of the same interface as `active`.
export function constructHTMLElement(active, newTarget, accepts, prototypeIn) {
  // (…steps 1–3: the definition the agent's active custom element constructor map names for NewTarget — the latest
  // entry, an upgrade's or "create an element"'s, the engine's (`ceConstructionTop`, whatever realm's constructor its
  // `super()` reaches) — else, a direct `new`, the current global object's registry's: a constructor only scoped
  // registries define is none)
  if (newTarget === active) throw new TypeError('Illegal constructor');
  const entry = ceStackView()[CE_CONSTRUCTING] !== 0 ? dom.ceConstructionTop(newTarget) : undefined;
  const definition = entry !== undefined ? entry[0] : globalDefinitionOf(newTarget);
  if (definition === undefined) {
    throw new TypeError(ctorHasAnyDefinition(newTarget)
      ? 'Illegal constructor: the custom element constructor is not registered with the global custom element registry.'
      : 'Illegal constructor');
  }
  if (!accepts(active, definition)) throw new TypeError('Illegal constructor');
  // (…steps 7–8: NewTarget's prototype, read once, after the checks — where it is no object, the interface prototype
  // of GetFunctionRealm(NewTarget), the engine's: a bound function's target's, a proxy's target's)
  let prototype = newTarget.prototype;
  if (prototype === null || typeof prototype !== 'object' && typeof prototype !== 'function') {
    prototype = prototypeIn(dom.functionRealm(newTarget), active);
  }
  const upgraded = entry?.[2];
  // (…step 9: no element on the definition's construction stack — a direct `new`, or "create an element" constructing
  // synchronously — a new one of the definition's local name, its interface the active function object's: for a
  // customized built-in, the extended built-in tag, its is value the definition's name, so the element and any later
  // clone re-resolve the definition)
  if (upgraded === undefined) {
    return elementObject(carrierOf(prototype), definition.localName, HTML_NS, undefined, null, definition, entry?.[1]);
  }
  // (…steps 10–14: the element an upgrade is constructing, given the prototype and left "already constructed" — a
  // TypeError for a second `super()` of it. An ordinary object's [[SetPrototypeOf]] refused — one a page made
  // non-extensible — returns false, no abrupt completion: the element keeps its prototype and is constructed, as Chrome
  // has it)
  if (upgraded === null) throw new TypeError("Failed to construct 'HTMLElement': This instance is already constructed");
  reflectSetPrototypeOf(upgraded, prototype);
  dom.ceMarkConstructed(newTarget);
  return upgraded;
}

// HTML's focusing steps, unfocusing steps and the focus update steps they run are the engine's (focus_update.rs): which
// focusable area each document has focused, which navigable's document the focus went into, what a chain's move blurs
// and focuses, in what order — the old chain where it parts from the new blurred first, each document's focused area
// designated, the new chain focused — and when a listener's own focus move ends them. What a script sees of them is
// fired here, each in the realm of what it is fired at (`focusLost`, `focusGained`, `windowFocusEvent`).
//
// The driver's own focusing (a label's activation, a reported validity problem, `select()`, the keys' focus) — the
// element, or what it stands for (focus.rs `focus_target`: a delegating shadow host's focusable area, a label's control),
// nothing where it is no focusable area — and the rendering update owed the focus fixup where a `:focus`-conditioned
// style took the element's box; `pointer` where a pointer's click focuses it (a label's control: no focus ring).
export function focusElement(el, pointer = false) {
  dom.focusingSteps(nidOf(el), pointer, false);
}
// …and scrolled into view where it is not, as a user's focus shows what it goes to.
export function focusAndShow(el, pointer = false) {
  dom.focusingSteps(nidOf(el), pointer, true);
}
// …the focusing steps the engine's algorithms run — a dialog's or a popover's — are its own.
// HTMLOrSVGElement's `focus(options)`: the focus indicated as `focusVisible` asks, and the element scrolled into view
// unless `preventScroll` (focus_update.rs `focusMethod`).
function focusMethod(el, options) {
  dom.focusMethod(nidOf(el), options.focusVisible === undefined ? -1 : options.focusVisible ? 1 : 0, options.preventScroll);
}
// …and the driver's: the viewport of the document `n` is in focused — keys sent to its body or root element.
export function focusViewport(n) {
  dom.focusViewport(nidOf(n));
}
// What had the focus losing it (null `related`: to another document, or to none): a text control commits its pending
// `change` first, then blur and focusout — FocusEvents, so the dispatch retargets `related` across shadow boundaries
// (shadow-relatedTarget) — and a customizable `<input list>` closes its datalist popover.
function loseFocus(prev, related) {
  commitChangeOnBlur(prev);
  fireEvent(prev, new FocusEvent('blur',     { __proto__: null, bubbles: false, cancelable: false, composed: true, view: globalThis, relatedTarget: related }));
  fireEvent(prev, new FocusEvent('focusout', { __proto__: null, bubbles: true,  cancelable: false, composed: true, view: globalThis, relatedTarget: related }));
  dom.comboboxHide(prev);
}
hostSteps.focusLost = (el, related) => {
  const realm = foreignRealmOf(el);
  if (realm !== null) realm.focusLost(el, related);
  else loseFocus(el, related);
};
// …the text of an `<input>` a key takes the focus to selected before it hears of that (Chrome, Firefox)…
const selectText = (control) => setSelectionRange(control, 0, WHOLE_TEXT, 'forward');
const WHOLE_TEXT = 0xFFFFFFFF;
hostSteps.selectText = (control) => {
  const realm = foreignRealmOf(control);
  if (realm !== null) realm.selectText(control);
  else selectText(control);
};
// …and what gains it: its document's selection where focusing it puts it (caret_moves.rs `focusCaret`) — an editing
// host with no selection in it the caret at its first caret position, one in it keeping its own (PM / Tiptap's
// beforeinput handler computes its edits from the selection, and bails without one); a text control's before it in its
// parent — then focus, relatedTarget what lost the focus ("If entry is the last entry in new chain, and entry is an
// Element, and the last entry in old chain is also an Element")…
function gainFocus(el, related) {
  const editable = isContenteditable(el);
  if (editable || isHtml(el, 'input') || isHtml(el, 'textarea')) {
    if (editable) feedStyleEngineSheets();
    const at = dom.focusCaret(el, realmHooks.selectionState(globalThis.document));
    if (at) realmHooks.collapseSelection(at[0][0], at[1], undefined, at[2]);
  }
  fireEvent(el, new FocusEvent('focus',   { __proto__: null, bubbles: false, cancelable: false, composed: true, view: globalThis, relatedTarget: related }));
}
hostSteps.focusGained = (el, related) => {
  const realm = foreignRealmOf(el);
  if (realm !== null) realm.focusGained(el, related);
  else gainFocus(el, related);
};
// …and then — where no `focus` listener moved the focus on (the engine's to say) — focusin, and a customizable
// `<input list>` its `<datalist>` popover open.
function focusIn(el, related) {
  fireEvent(el, new FocusEvent('focusin', { __proto__: null, bubbles: true,  cancelable: false, composed: true, view: globalThis, relatedTarget: related }));
  dom.comboboxShow(el);
}
hostSteps.focusIn = (el, related) => {
  const realm = foreignRealmOf(el);
  if (realm !== null) realm.focusIn(el, related);
  else focusIn(el, related);
};
// …and a Window its `blur` or `focus` as its document leaves the focus chain or joins it: "If entry is a Document
// object, let blur event target be that Document object's relevant global object".
hostSteps.windowFocusEvent = (realm, type) => {
  hooksOf(realmGlobalOf(realm) ?? NO_GLOBAL)?.windowFocus?.(type);
};
realmHooks.windowFocus = (type) => {
  try { fireEvent(globalThis, new FocusEvent(type, { __proto__: null, bubbles: false, cancelable: false, composed: true, view: globalThis, relatedTarget: null })); } catch (_) {}
};
const NO_GLOBAL = { __proto__: null };
// Geometry comes from the box layout (walk.rs → layout.rs) — ONE geometry, the same boxes that
// back `obscured?` / `Node#rect` / `drag_to`, so a synthetic pointer and the page's own math
// agree the way they do in a real browser. It has no glyph shaping and no real line-breaking
// algorithm, but it is real: text is measured with the font's own advances, inline content flows
// and breaks into lines, flex and grid size their items, and a non-rendered element measures 0×0
// at the origin like it should.
//
// Load-bearing properties this has to keep: jQuery `:visible` / Stimulus / IntersectionObserver
// probes must not read a rendered element as hidden (a rendered block has a non-zero width, and
// `getClientRects()` is non-empty for anything with a box), and Discourse's `_moveSelection` (J/K)
// does `articles.find(rect.top >= headerOffset())`, which needs tops that increase down the page.
// The element that answers for the VIEWPORT's client and scroll sizes (CSSOM View `clientHeight` / `scrollHeight`):
// the document's scrolling element — the root in standards mode, the BODY in quirks mode, whose `scrollTop` is the
// viewport's there too (scroll_boxes.rs `scroll_holder`), so `scrollHeight - clientHeight - scrollTop` stays one question. A
// quirks body that scrolls ITSELF is no such element (Chrome: its own 3000, not the viewport's).
function isViewportElement(el) {
  const doc = nodeDocumentOf(el);
  return !!doc && el === styleEngineScrollingElement(doc);
}
// HTML "submit a form" — the interactive entry shared by requestSubmit() and a
// submit-button activation: it runs constraint validation and fires the submit
// event before constructing the entry list.
// (…an image submitter's selected coordinate is this submission's alone: the next starts from the origin)
// (…`byUser` by a user's activation: a button clicked, Enter in a field)
export function submitForm(form, submitter, interactive, byUser = false) {
  try {
    return runFormSubmit(form, submitter, !interactive, byUser);
  } finally {
    if (submitter) forgetSelectedCoordinate(submitter);
  }
}
// The last submission a user asked for that a control held back, as `[its form, the first control that did, a line that says so]`
// — for the driver to tell the test that waits for its answer (browser.rb `held_back_submission`) — until the form is submitted.
let heldBack = null;
function holdBack(form) {
  const control = listFilter(formControlElements(form), suffersConstraintFailure)[0];
  if (control === undefined) return;
  const { name, id } = attrsOf(control);
  heldBack = [form, control, `The form was not submitted: "${name || id || localNameOf(control)}" is invalid (${validationMessageOf(control)})`];
  hostObject.submissionHeldBack(realmHooks.realmId());
}
const submitted = (form) => { if (heldBack !== null && heldBack[0] === form) heldBack = null; };
hostSteps.heldBackSubmission = () => {
  if (heldBack === null) return null;
  const form = heldBack[0], control = heldBack[1], line = heldBack[2];
  return isConnected(form) && isConnected(control) && suffersConstraintFailure(control) ? line : null;
};
// HTML "submit" (§4.10.21.3), as the engine sequences it (form_entries.rs `formSubmitNext`: the cannot-navigate checks,
// the re-entrancy flags, the sandbox, user validity, `novalidate`, a `dialog` method's closing): each step taken here as
// it says, and what it asks answered. `fromSubmitMethod` true ⇒ the caller is form.submit(), which fires no events and
// validates nothing. Whether the form submitted.
export function runFormSubmit(form, submitter, fromSubmitMethod, byUser = false) {
  const f = nidOf(form), s = submitter ? nidOf(submitter) : -1, how = fromSubmitMethod ? SUBMIT_METHOD : 0;
  let entryList = null, step = dom.formSubmitNext(f, s, how, SUBMIT_BEGIN, false);
  try {
    while (typeof step === 'number') {
      switch (step) {
        case SUBMIT_REFUSED:
          logFormsRefused(form);
          return false;
        // (…the constraints interactively validated: `invalid` fired at each control that fails)
        case SUBMIT_VALIDATE: {
          const valid = formReportValidity(form);
          if (!valid && byUser) holdBack(form);
          step = dom.formSubmitNext(f, s, how, step, valid);
          break;
        }
        case SUBMIT_EVENT: {
          submitted(form);
          const ev = new SubmitEvent('submit', { __proto__: null, bubbles: true, cancelable: true, submitter: submitter || null });
          step = dom.formSubmitNext(f, s, how, step, fireEvent(form, ev));
          break;
        }
        // (…`new FormData`'s steps: `formdata` fired once, its constructing-entry-list flag up meanwhile)
        case SUBMIT_ENTRY_LIST:
          entryList = submissionFormData(form, submitter);
          step = dom.formSubmitNext(f, s, how, step, true);
          break;
        // (…the navigation planned with that list, so a handler's mutations are honoured)
        case SUBMIT_PLAN:
          submitted(form);
          recordFormSubmission(form, submitter || null, entryList, fromSubmitMethod, byUser);
          step = dom.formSubmitNext(f, s, how, step, true);
          break;
      }
    }
  } catch (e) {
    dom.formSubmitNext(f, s, how, SUBMIT_ABORT, false);
    throw e;
  }
  return step;
}
// HTMLElement's `click()` (htmlElementMembers) — and the driver's, which a page's `click` never replaces: HTML "fire a
// synthetic pointer event" named click, its activation the dispatch's (`activationBehavior`), as any click's. jQuery
// clicks a hidden submit button, Rails-UJS a confirmed action's, Avo a filter's hidden link.
// `user`: what the user whose action clicks it holds — the keys of a keyboard's activation or of an implicit
// submission's default button; the keys, pointer and point of a click a label passes on — its click then trusted,
// theirs, carrying them (Chrome's); none for a script's `click()`. `labeled`: whether a label passed it on.
export function clickElement(el, user = null, labeled = false) {
  // (…none at all of a disabled form control: no event, no activation — a script's `dispatchEvent` of one still fires;
  // and none of one whose click is in progress: a listener's `click()` of the element it is clicking — HTML `click()`
  // step 2, its "click in progress flag")
  const realm = documentRealmOf(el);
  if (realm !== null) {
    inRealm(realm, 'clickElement', el, user, labeled);
    return;
  }
  if (isActuallyDisabled(el) || clicksInProgress.has(el)) return;
  clicksInProgress.add(el);
  // (…a PointerEvent of no pointer (-1, no type), composed — it crosses shadow boundaries to the host — its view the
  // window, Chrome's and Firefox's; one at no point selects no coordinate: an image button's activation by it submits
  // the origin)
  const ev = new PointerEvent('click', { __proto__: null, bubbles: true, cancelable: true, composed: true, view: globalThis, pointerId: -1, ...user });
  const state = eventState(ev);
  state.noPoint = !(user && user.clientX !== undefined);
  state.labeled = labeled;
  try {
    if (user) dispatchEventForUserAction(el, ev);
    else      dispatchEvent(el, ev);
  } catch (_) {
  } finally {
    clicksInProgress.delete(el);
  }
}
// HTML "navigate" this frame's navigable, the steps it runs at once: the navigation its latest (a load it queued for an
// earlier one fires for nothing), and the rest — its document asked whether it may be unloaded, its response fetched, that
// document unloaded, the next one made, its `load` — queued as a task (`realmHooks.onFrameSrcAssigned`), the old document the
// frame's until it runs. Shared by `navigateByAttributes` and `reloadFrame`. `navFrom` (a slot of the
// documents the navigation carries: frame-nav.js `FC_*`) preloads the document — used by reload to reuse a blob:'s
// retained bytes; null means rebuild from the current src/srcdoc.
// `historyUrl`: the session history entry the navigation pushes as it commits (a `src` change's), none for a reload;
// `url`: the URL it goes to, where it is no `src` — a navigation of the nested document from within.
// `prompted`: its document is asked no more — a traversal's, before its step; a reload's, as it was asked for; a
// javascript: URL's result, which HTML "navigate to a javascript: URL" replaces it with unasked. `replace`, an attributes'
// navigation's: whether that entry replaces the current one, undefined for any other.
export function renavigateFrame(el, navFrom, isReload = false, historyUrl = null, url = undefined, begun = undefined, prompted = false, replace = undefined) {
  let oldRealmId = frameRealmOf(el);
  if (navigationIgnored(oldRealmId)) return;
  // The URL the navigation goes to is the one it starts with — a beforeunload handler rewriting `src` is a navigation
  // of its own, ignored (Chrome).
  // (…its attribute's: frame_navigation.rs `frameAttributeSrc`)
  const navSrc = url !== undefined ? url : dom.frameAttributeSrc(nidOf(el));
  // (…a `javascript:` URL's, which leaves the one under way alone, run in the document the frame has — its initial
  // about:blank, made now, where none was yet; none of a `src` its `srcdoc` outranks)
  if (navFrom == null && navSrc != null && (url !== undefined || attrsOf(el).srcdoc == null)) {
    if (oldRealmId == null && isConnected(el) && dom.frameJavascriptURL(nidOf(el), null, navSrc)) {
      realmHooks.frameWindow(el, false, true);
      oldRealmId = frameRealmOf(el);
    }
    const script = oldRealmId != null ? dom.frameJavascriptURL(nidOf(el), oldRealmId, navSrc) : undefined;
    if (script !== undefined) {
      if (script !== null) engineOf(realmGlobalOf(oldRealmId)).runJavascriptURL(script, hostNamespace.contextOf(nodeDocumentOf(el)), true);
      return;
    }
  }
  // (…and its `srcdoc`, of an attributes' navigation)
  const navSrcdoc = url === undefined ? attrsOf(el).srcdoc : undefined;
  let blob = null;
  if (replace !== undefined) {
    // (…a `blob:` URL's blob taken ahead of the listeners it is asked by, which may revoke it: Chrome 159, Firefox 162)
    if (oldRealmId != null && navSrc !== null && stringStartsWith(navSrc, 'blob:') && attrsOf(el).srcdoc == null) blob = blobContent(navSrc);
    // (…its document asked before the attribute's write returns, as a script's navigation of it is: location_navigation.rs
    // `may_unload` — but a plugin's, asked as its response makes a document — the navigation under way, and what it carries,
    // left alone where it goes no further — a hyperlink's into the frame asked of first)
    if (oldRealmId != null && isFrameElement(el)) {
      dom.askOfPlanned(oldRealmId);
      if (frameRealmOf(el) !== oldRealmId) return;
      if (!mayUnloadFrame(oldRealmId)) return;
      prompted = true;
    }
    // (…a pending scripted-nav response superseded, and the retained blob bytes stale)
    setFrameContent(el, FC_LOADED, null);
    setFrameNav(el, FN_HISTORY_REPLACE, replace);
  }
  // (…its attributes' navigation, or a reload, begun now — not a javascript: URL's result, which HTML "navigate" makes
  // the document of with no ongoing navigation set, nor the host's, which cancelled it as it was planned
  // (frame_navigation.rs `plan_location`) — cancelling a form's planned one: its request, not yet sent, never is —
  // Chrome and Firefox send none for `submit()` and then `src` / `srcdoc` set, or a reload)
  if (url === undefined && navFrom !== FC_NAV) {
    dom.cancelFrameNavigation(nidOf(el));
    frameNavigationFinalized(el);
  }
  // The rest of the steps HTML "navigate" runs at once, the engine's (frame_navigation.rs `renavigateFrame`): the
  // navigation the container's latest — a load an earlier one queued fires for nothing, and the container's document's own
  // load, which that delayed, asked about again — the old document the frame's, its window the one `contentWindow`
  // answers (as Chrome's), until the navigation's task (`realmHooks.frameWindow`, `commit`); a frame no task is coming for
  // — one disconnected — unloads it now.
  const coming = realmHooks.onFrameSrcAssigned !== undefined;
  const later = dom.renavigateFrame(nidOf(el), navFrom ?? -1, isReload, historyUrl, url === undefined, navSrc, begun, prompted, coming, navSrcdoc);
  if (blob && later) setFrameContent(el, FC_NAV, blob);
  if (later && replace !== undefined && oldRealmId != null && isFrameElement(el)) stepsOf(realmGlobalOf(oldRealmId)).abortForNavigation();
  realmHooks.loadBlockerSettled?.();
  if (!later) {
    recordFrameHistory(el, oldRealmId);
    if (oldRealmId != null) tearDown(oldRealmId, TEARDOWN_NAVIGATED);
    dom.setFrameRealm(nidOf(el), -1);   // re-navigation rebuilds the realm
  }
  if (!isConnected(el) || !coming) return;
  // (…its build a task, paced where the frame loaded this instant — a handler navigating it on every load:
  // `maybeFireFrameLoad`)
  realmHooks.onFrameSrcAssigned(el);
}
// …by its attributes (HTML "process the iframe attributes", a plugin's resource), its entry `historyUrl` — null for none —
// one in place of the current one where `replace`.
export function navigateByAttributes(el, replace, historyUrl) {
  renavigateFrame(el, null, false, historyUrl, undefined, undefined, false, replace);
}
// HTML "reload": re-navigate this nested browsing context to its CURRENT
// document (same URL — unlike a src change). `location.reload()` in a frame
// realm routes here (via reloadFrameByRealm) so it runs in the owning
// realm, never disposing the child realm while its own reload() is on the
// stack. A blob: frame reuses the bytes retained at build (frame-nav.js `FC_LOADED`)
// so reload still works after the blob URL was revoked (HTML keeps the blob
// alive for the loaded document's lifetime); other sources re-resolve from src.
export function reloadFrame(el) {
  if (!isFrameElement(el) && !isPluginElement(el)) return;
  // Mark the imminent rebuild as a RELOAD navigation (isReload=true) so a controlling
  // service worker's fetch event sees `request.isReloadNavigation === true` (consumed +
  // cleared in realmHooks.frameWindow). Both location.reload() and history.go(0) route here.
  // (…the bytes of the document it loaded last where that is the one it reloads: frame_navigation.rs `renavigateFrame`)
  // (…its document asked as `reload()` was called: location_navigation.rs `may_unload`)
  renavigateFrame(el, FC_LOADED, true, null, undefined, undefined, true);
}
// Element's attribute steps (DOM §4.9), what its members and the driver's own code call — the engine's
// (attributes.rs): names and values strings (a value of any type its string: the driver's own callers pass numbers). Its
// reads are native-query-shadow.js's (`getAttribute` …).
export function setAttribute(el, name, value) { writeAttribute(el, ATTR_SET, name, String(value)); }
// …of a namespace and a prefix (null for none), its names as they are: the parser's.
export function bindAttribute(el, namespace, prefix, localName, value) { writeAttribute(el, ATTR_BIND, namespace, prefix, localName, value); }
function setAttributeNS(el, namespace, qualifiedName, value) { writeAttribute(el, ATTR_SET_NS, namespace, qualifiedName, String(value)); }
// "set an attribute value" with the null namespace — distinct from setAttribute, which matches the first attribute by
// QUALIFIED name (so it would update a same-named attribute in ANOTHER namespace): a dataset write, its local name not
// colon-split (a `data-a:b` name is a valid attribute, not a prefix:local pair).
function setAttrValueNullNS(el, localName, value) { writeAttribute(el, ATTR_SET_NULL_NS, String(localName), String(value)); }
export function removeAttribute(el, name) { writeAttribute(el, ATTR_REMOVE, name); }
function removeAttributeNS(el, namespace, localName) { writeAttribute(el, ATTR_REMOVE_NS, namespace, localName); }
function removeAttrKey(el, key) { writeAttribute(el, ATTR_REMOVE_KEY, key); }
// (…what a reflected IDL attribute writes with: reflect.js)
setAttributeWriters(setAttribute, removeAttribute);
// …a bound Attr's `value` written (with the steps of setAttribute).
function setAttrNodeValue(el, key, value) { writeAttribute(el, ATTR_SET_KEY, key, value); }
// Stable, live Attr node for the attribute stored under `key`. Cached on the element so `getAttributeNode` returns the
// same identity each call.
export function attrNodeFor(el, key) {
  const cache = (rareDataOf(el, true).attrNodes ??= {});
  let a = cache[key];
  if (!a) {
    const parts = dom.attrName(el, key), ns = parts[0], prefix = parts[1], localName = parts[2];
    // (…its node document its element's while it is one of them: none of its own to hold)
    a = madeBy(el, 'attributeNode', localName, ns, prefix, attrsOf(el)[key], null);
    bindAttr(a, el, key);
    cache[key] = a;
  }
  return a;
}
// Detach the cached Attr node (if any) at `key`, the attribute's value `value` gone with it: a held reference reads its
// last value and a null owner, per the DOM "remove an attribute" steps.
function detachAttrNode(el, key, value) {
  const nodes = rareDataOf(el)?.attrNodes;
  const a = nodes && nodes[key];
  if (!a) return;
  setAttrOwnValue(a, value);
  setNodeDocumentOf(a, nodeDocumentOf(el));   // (…its node document its element's, which it keeps)
  bindAttr(a, null, null);
  delete nodes[key];
}
// Bind a detached Attr into this element's attributes (setAttributeNode): the one of its namespace and local name
// replaced, else it appended.
function bindAttrNode(el, attr) {
  const made = changeAttribute(el, ATTR_BIND, namespaceOf(attr), prefixOf(attr), localNameOf(attr), attrOwnValueOf(attr));
  const key = made[1];
  setNodeDocumentOf(attr, null);   // (…its element's from here: none of its own to hold — `nodeDocumentOf`)
  bindAttr(attr, el, key);
  (rareDataOf(el, true).attrNodes ??= {})[key] = attr;
  attributeChanged(el, made);
}
// HTML "update the image data" for an image element — an `<img>`, an SVG `<image>`, an `<input type=image>` — whatever
// asks for it: an attribute that selects its source set or changed, its creation by the parser, a clone, an adoption into
// a fully active document, a `<picture>`'s `<source>` changing. The engine's (image_requests.rs `imageUpdate`), in the
// realm whose document the element is in — its tasks that realm's event loop's, the load they delay its document's — which
// another realm's code asks: an image a main-realm clone made, adopted into a frame's document, stays in the main
// realm's arena. (…`flags`: `IMAGE_STABLE`, its stable state come already, none to await, `IMAGE_PARSED`, the
// parser's own update, `IMAGE_RESUMED`, only the fetch lazy loading put off made, and `IMAGE_MADE`, a fragment's or a
// clone's, just made with its attributes)
export function loadImageResource(el, flags = 0) {
  const doc = nodeDocumentOf(el);
  if (doc !== globalThis.document) {
    foreignRealmOf(doc)?.updateImageData(el, flags);
    return;
  }
  // (…a realm without the host's image loader — an early-boot or stripped build — loads none: its images stay inert, no
  // load and no error, rather than every one broken)
  if (typeof hostObject.imageFetch === 'function') dom.imageUpdate(el, flags, obtainHost());
}
// A `<picture>`'s sources changed — one inserted, removed, or an attribute of one that selects its images — or an `<img>`
// went into or out of one: "update the image data" run again for each the engine says the change owes it to
// (image_requests.rs `takePictureImages`: those the source was or is a previous sibling of, those moved), their own
// attributes untouched (their boxes the engine marked).
function updatePictureImages() {
  for (let i = 0, list = dom.takePictureImages(); i < list.length; i++) {
    try { loadImageResource(list[i]); } catch (_) {}
  }
}
// A host thread's image result, delivered by Ruby's `deliver_image_fetches` to the realm that began the fetch
// (`imageFetchRealm`): its bitmaps taken off the host's transfer and the result landed by the engine (image_requests.rs
// `imageFetchLand`) — `true` telling the deliverer the id was this realm's.
hostSteps.applyAsyncImage = hostTask((id, r) => dom.imageFetchLand(id, takeHostBitmaps(r), obtainHost()));
hostSteps.imageFetchRealm = (id) => dom.imageFetchRealm(id);
hostSteps.imageFetchAwaited = (id) => dom.imageFetchAwaited(id);
// …and the images and the frames whose load lazy loading put off, at the rendering update: each that intersects the
// viewport now loaded (image_requests.rs `imageLazyResume`, frame_navigation.rs `lazyFramesDue`), on a layout made current
// only where one waits.
realmHooks.resumeLazyLoads = () => {
  if (!dom.lazyLoadsPending()) return;
  NATIVE_REALM.ensureLayout(LAY_OUT_SHOWN);
  dom.imagesReact(true, obtainHost());
  dom.imageLazyResume(obtainHost());
  for (let i = 0, due = dom.lazyFramesDue(); i < due.length; i++) resumeLazyFrame(due[i]);
};
// An element's or a shadow root's `innerHTML` (DOM Parsing): its children's serialization — in an XML/XHTML document
// the XML one (require-well-formed).
export function innerHTMLOf(node) {
  return isHtmlDocument(nodeDocumentOf(node)) ? serializeChildren(node) : xmlSerializeInner(node);
}
// …and its setting: the children replaced by the fragment parse of `input` (sanitizer.js `parserInput`) — the XML one in
// an XML document, whose well-formedness error throws before anything changes — a `<template>`'s content's, not its own.
function setInnerHTML(node, input) {
  const target = insertionTargetOf(node);
  if (isHtmlDocument(nodeDocumentOf(node))) return insertMarkup(target, ALL_CHILDREN, null, input, false);
  const realm = makingRealmOf(node);
  if (realm !== null) return inRealm(realm, 'setInnerHTML', node, input);
  // (…an HTML template's into its contents, in an XML document as in an HTML one: DOM Parsing's `innerHTML`)
  changeChildren(target, ALL_CHILDREN, parseXmlFragment(markupOf(input), parserContextOf(node), node), null, target === node);
}
// "Target for HTML insertion" (HTML): a template's contents, else the element, or the shadow root, itself.
const insertionTargetOf = (node) => (isHtml(node, 'template') ? templateContent(node) : node);
// "Parser context element": that of a parse for `target`, an element or a fragment of an element's — its host.
const parserContextOf = (target) => (nodeTypeOf(target) === NODE_ELEMENT ? target : hostOf(target));
// The fragment parse of `input` for `target`, in its parser context element's context — the form element pointer that one's
// nearest form — its elements of `target`'s registry, inserted into it before `before` (null: last) in place of `removing`
// (`changeChildren`): template contents' inert, their document loading and upgrading nothing. With `declarative`, all but
// `innerHTML`'s, the declarative shadow roots the markup makes are attached. (…parsed by the node's own realm, whose
// objects the nodes made are and whose named properties learn their names: `makingRealmOf`)
function insertMarkup(target, removing, before, input, declarative) {
  const context = parserContextOf(target), realm = makingRealmOf(context);
  if (realm !== null) return inRealm(realm, 'insertMarkup', target, removing, before, input, declarative);
  const inert = target !== context && isHtml(context, 'template');
  changeChildren(target, removing, parseFragment(input, context, declarative, target, inert), before, !inert);
}
// Whether `el` is a context "parse HTML for insertion" parses nothing safely in: a script, whose text any markup is.
const isScriptContext = (el) => isHtml(el, 'script') || isSvg(el, 'script');

// ── The HTML insertion methods (HTML §8.5.2): an Element's, a ShadowRoot's and, of those beside a node, a CharacterData's. ──
//
// Each parses with the HTML parser, in an XML document too, and attaches the declarative shadow roots the markup makes: a
// `safe` one of what the sanitizer keeps, and nothing in a script; an `Unsafe` one (`unsafely`) as its options say, once
// Trusted Types have had their say of them.
function insertHTML(target, removing, before, markup, options, safe) {
  if (safe && isScriptContext(parserContextOf(target))) return;
  insertMarkup(target, removing, before, parserInput(markup, options, safe), true);
}
function setHTML(node, markup, options, safe = true) {
  insertHTML(insertionTargetOf(node), ALL_CHILDREN, null, markup, options, safe);
}
function appendHTML(node, markup, options, safe = true) {
  insertHTML(refuseRoot(insertionTargetOf(node)), null, null, markup, options, safe);
}
function prependHTML(node, markup, options, safe = true) {
  const target = refuseRoot(insertionTargetOf(node));
  insertHTML(target, null, childAtOf(target, 0), markup, options, safe);
}
function beforeHTML(node, markup, options, safe = true) {
  const parent = insertionParentOf(node);
  if (parent !== null) insertHTML(refuseRoot(parent), null, node, markup, options, safe);
}
function afterHTML(node, markup, options, safe = true) {
  const parent = insertionParentOf(node);
  if (parent !== null) insertHTML(refuseRoot(parent), null, nextSiblingOf(node), markup, options, safe);
}
function replaceWithHTML(node, markup, options, safe = true) {
  const parent = insertionParentOf(node);
  if (parent !== null) insertHTML(refuseRoot(parent), node, nextSiblingOf(node), markup, options, safe);
}
function unsafely(method, sink, node, html, options) {
  const input = trustedInput(node, html, options, sink);
  method(node, input.markup, input.options, false);
}
// "Parent for HTML insertion": null for none, and a HierarchyRequestError where no element gives the parse its context.
function insertionParentOf(node) {
  const parent = parentNodeOf(node);
  if (parent === null || (nodeTypeOf(parent) === NODE_ELEMENT ? !isHtml(parent, 'template') : nodeTypeOf(parent) === NODE_FRAGMENT && hostOf(parent) !== null)) return parent;
  throw new DOMException('HTML cannot be inserted beside a child of this node.', 'HierarchyRequestError');
}
function refuseRoot(target) {
  if (isHtml(target, 'html')) throw new DOMException('HTML cannot be inserted among the children of an <html> element.', 'HierarchyRequestError');
  return target;
}

// ── The HTML streaming methods (HTML §8.5.3): the same, of a markup written to the stream each returns. ──
// (…`node`, whose method it is, of the realm the stream is made in)
function streamHTMLInto(node, target, before, options, safe) {
  const context = parserContextOf(target), doc = nodeDocumentOf(context);
  if (isScriptContext(context)) throw new DOMException('HTML cannot be streamed into a script.', 'NotSupportedError');
  if (!hasNoBrowsingContext(doc) && !dom.documentFullyActive(nidOf(doc))) throw new DOMException('The document has been destroyed.', 'InvalidStateError');
  const input = parserInput(null, options, safe), realm = makingRealmOf(node);
  return realm !== null ? inRealm(realm, 'streamInto', target, before, context, input) : streamInto(target, before, context, input);
}
function streamHTML(node, options, safe = true) {
  const target = insertionTargetOf(node), stream = streamHTMLInto(node, target, null, options, safe);
  changeChildren(target, ALL_CHILDREN, NO_NODES, null);
  return stream;
}
function streamAppendHTML(node, options, safe = true) {
  return streamHTMLInto(node, refuseRoot(insertionTargetOf(node)), null, options, safe);
}
function streamPrependHTML(node, options, safe = true) {
  const target = refuseRoot(insertionTargetOf(node));
  return streamHTMLInto(node, target, childAtOf(target, 0), options, safe);
}
function streamBeforeHTML(node, options, safe = true) {
  return streamHTMLInto(node, streamingParentOf(node), node, options, safe);
}
function streamAfterHTML(node, options, safe = true) {
  return streamHTMLInto(node, streamingParentOf(node), nextSiblingOf(node), options, safe);
}
function streamReplaceWithHTML(node, options, safe = true) {
  const stream = streamAfterHTML(node, options, safe);
  childNodeRemove(node);
  return stream;
}
function streamUnsafely(method, sink, node, options) {
  return method(node, trustedOptions(node, options, true, sink), false);
}
// "Parent for HTML streaming": a stream has somewhere to go, as an insertion need not.
function streamingParentOf(node) {
  const parent = insertionParentOf(node);
  if (parent === null) throw new DOMException('This node has no parent to stream HTML into.', 'HierarchyRequestError');
  return refuseRoot(parent);
}
// In an XML/XHTML document `outerHTML` getting is the XML serialization of the
// element itself (require-well-formed), mirroring the innerHTML getter.
export function outerHTMLOf(el) {
  return isHtmlDocument(nodeDocumentOf(el)) ? serializeElement(el) : xmlSerializeOuter(el);
}
// `el.outerHTML = html` (DOM Parsing spec): parse `input` as a fragment and
// replace this element with the result, within this element's parent.
function setOuterHTML(el, input) {
  const parent = parentOrHostOf(el);
  // No parent → the parsed nodes would be unreferenceable; spec leaves this
  // a no-op. A Document parent can't have its child replaced this way.
  if (parent == null) return;
  if (nodeTypeOf(parent) === NODE_DOC) {
    throw new DOMException("Cannot set the 'outerHTML' property on an element whose parent is a Document.", 'NoModificationAllowedError');
  }
  const realm = makingRealmOf(el);
  if (realm !== null) return inRealm(realm, 'setOuterHTML', el, input);
  // In an XML/XHTML document the replacement is parsed as an XML fragment (context = the parent element).
  const nodes = isHtmlDocument(nodeDocumentOf(el)) ? parseFragment(input, parent) : parseXmlFragment(markupOf(input), parent);
  // Spec (DOM Parsing): "replace this with the new nodes within parent" — a
  // single DOM "replace", so observers see ONE childList record (removedNodes
  // = [this], addedNodes = the parsed nodes), not a remove + separate inserts.
  changeChildren(parent, el, nodes, nextSiblingOf(el), true);
}
// `insertAdjacentHTML(position, html)`, of the `input` that is — DOM spec method. Forem's
// initializeBroadcast uses `el.insertAdjacentHTML('afterbegin', …)`
// to inject the announcement banner. Positions: `beforebegin` /
// `afterbegin` / `beforeend` / `afterend`.
function insertAdjacentHTML(el, position, input) {
  const pos = asciiLower(position), parent = parentOrHostOf(el);
  // Resolve the context element per spec; an unknown position is a
  // SyntaxError, and beforebegin/afterend with no element parent (null or a
  // Document) is a NoModificationAllowedError.
  if (pos === 'beforebegin' || pos === 'afterend') {
    if (!parent || nodeTypeOf(parent) === NODE_DOC) {
      throw new DOMException("Failed to execute 'insertAdjacentHTML' on 'Element': The element has no parent.", 'NoModificationAllowedError');
    }
  } else if (pos !== 'afterbegin' && pos !== 'beforeend') {
    throw new DOMException(adjacentPositionError('insertAdjacentHTML', position), 'SyntaxError');
  }
  const realm = makingRealmOf(el);
  if (realm !== null) return inRealm(realm, 'insertAdjacentHTML', el, position, input);
  // XML/XHTML document → XML fragment parsing (context per spec: the parent for
  // beforebegin/afterend, this element otherwise); malformed markup throws SyntaxError.
  // (…its elements of the registry of the node it is parsed for, a body made for it or not: the parent's — a shadow
  // root's — for beforebegin/afterend)
  const doc = nodeDocumentOf(el);
  const node = (pos === 'beforebegin' || pos === 'afterend') ? parent : el;
  const ctx = fragmentContextOf(node, doc);
  const frag = isHtmlDocument(doc) ? parseFragment(input, ctx, false, node) : parseXmlFragment(markupOf(input), ctx, node);
  // (…inserted as the fragment they are: one insertion, one record)
  if (pos === 'beforebegin')     changeChildren(parentOrHostOf(el), null, frag, el, true);
  else if (pos === 'afterbegin') changeChildren(el, null, frag, childAtOf(el, 0), true);
  else if (pos === 'beforeend')  changeChildren(el, null, frag, null, true);
  else /* afterend */            changeChildren(parentOrHostOf(el), null, frag, nextSiblingOf(el), true);
}
// Shared "insert adjacent" core for insertAdjacentElement / insertAdjacentText
// (NOT insertAdjacentHTML, which has its own context algorithm). beforebegin /
// afterend with no parent return null; an unknown position is a SyntaxError;
// a Document parent surfaces as HierarchyRequestError from the pre-insertion
// validity inside insertBefore (NOT the NoModificationAllowedError that
// insertAdjacentHTML raises). `member` is which one's, for the error's message.
function insertAdjacent(el, position, node, member) {
  const pos = asciiLower(position), parent = parentOrHostOf(el);
  if (pos === 'beforebegin')     { if (!parent) return null; insertBefore(parent, node, el); }
  else if (pos === 'afterbegin') { insertBefore(el, node, childAtOf(el, 0)); }
  else if (pos === 'beforeend')  { appendChild(el, node); }
  else if (pos === 'afterend')   { if (!parent) return null; insertBefore(parent, node, nextSiblingOf(el)); }
  else throw new DOMException(adjacentPositionError(member, position), 'SyntaxError');
  return node;
}
// Element's attachShadow(): DOM "attach a shadow root" of a ShadowRootInit (its members converted: `mode`,
// `slotAssignment`, `clonable`, `delegatesFocus`, `serializable`, `customElementRegistry`).
function attachShadow(el, init) {
  const asked = (init.delegatesFocus ? SHADOW_DELEGATES_FOCUS : 0) | (init.slotAssignment === 'manual' ? SHADOW_MANUAL_SLOTS : 0) |
    (init.mode === 'closed' ? SHADOW_CLOSED : 0) | (init.clonable ? SHADOW_CLONABLE : 0) | (init.serializable ? SHADOW_SERIALIZABLE : 0);
  return attachShadowRoot(el, asked, askedRegistry(nodeDocumentOf(el), init.customElementRegistry, 'Element', 'attachShadow'));
}
// DOM "attach a shadow root" of the SHADOW_* flags `asked` (dom.rs) and the custom element registry `registry`
// (undefined: its node document's, the scoped one it was initialized with where it was) to `el` — refused, a
// declarative root reused, or a new root of those flags, as the engine plans it (custom_elements.rs
// `attachShadowPlan`).
function attachShadowRoot(el, asked, registry) {
  const flags = dom.attachShadowPlan(el, asked);
  if (flags === ATTACH_REUSE) {
    const ex = shadowRootOf(el);
    // "Replace all with null within shadow" — a TREE MUTATION, recorded like any other. Emptying it
    // silently left the host's old declarative boxes laid out (Chrome drops to height 0, we kept 50),
    // queued no MutationObserver record where Chrome queues a childList one, and left every memo keyed
    // on a child-list record — the cascade's structural-context epochs and the enclosing-shadow-root
    // stamp among them — describing a tree that no longer exists.
    if (changeChildren(ex, ALL_CHILDREN, NO_NODES, null).length !== 0) markLayoutDirty(el, true);
    setShadowIs(ex, SHADOW_DECLARATIVE, false);
    return ex;
  }
  const sr = madeBy(el, 'shadowRootNode');
  // The shadow tree's custom element registry, which the elements parsed into it inherit: none set the window's of its
  // node document, the host's — null in an inert one.
  const doc = nodeDocumentOf(el);
  setCeRegistryOf(sr, registry === undefined ? ceRegistryOf(doc) : registry);
  setNodeDocumentOf(sr, doc);
  // (…the host's and the root's link, the engine's — which notes the page has a shadow host, dom.rs `has_shadow_hosts`,
  // and marks what it shows: its empty shadow tree from now on, its light children out of the flat tree)
  arenaAttachShadow(el, sr, flags);
  engineWritten();
  return sr;
}
// DOM "set an attribute" of an Attr — `setAttributeNode`, `setAttributeNodeNS` and NamedNodeMap's `setNamedItem(NS)`:
// adopt it into this element's attribute list, replacing any existing attribute with the same (namespace, local
// name), and return the replaced Attr (or null). An InUseAttributeError if it is another element's.
export function setAttributeNode(el, attr) {
  if (attrOwnerOf(attr) != null && attrOwnerOf(attr) !== el) {
    throw new DOMException("The attribute is in use by another element.", "InUseAttributeError");
  }
  // (…an attribute of another document — another realm's too — is adopted into this element's)
  setNodeDocumentOf(attr, nodeDocumentOf(el));
  const key = attrKeyNS(el, namespaceOf(attr), localNameOf(attr));
  const oldAttr = key != null ? attrNodeFor(el, key) : null;
  if (oldAttr === attr) return attr;
  if (oldAttr) detachAttrNode(el, attrStoreKeyOf(oldAttr), attrValueOf(oldAttr));
  bindAttrNode(el, attr);
  return oldAttr;
}
// …the members': the attribute's value a Trusted Types sink's where it is one of the element's.
function setTrustedAttributeNode(el, attr) {
  const value = attrValueOf(attr), trusted = trustedAttributeNode(el, attr, value);
  // (…an attribute that is the element's already as it is: DOM "set an attribute", whose value a policy is asked of all the same)
  if (trusted !== value && attrOwnerOf(attr) == null) setAttrValue(attr, trusted);
  return setAttributeNode(el, attr);
}
// The CSSStyleSheet a sheet owner — a `<style>`, a `<link>`, an `<?xml-stylesheet?>` — made of the sheet it has
// (`ownerSheetView`, `piSheet`): none once it obtained another, a new block or the owner inserted again (sheet_owners.rs),
// which leaves that one with no owner node (CSSOM: the old sheet is removed from the document).
function ownerSheetOf(owner) {
  const sheet = rareDataOf(owner)?.sheet;
  return sheet != null && sheetOwnerOf(sheet) === owner ? sheet : null;
}
// (…whether it has one — no page can tell, as a `sheet` read makes one: what the web fonts spec asks to hold that a face
// is found with no CSSOM built)
hostSteps.ownerSheetMade = (owner) => ownerSheetOf(owner) !== null;
function dropSheet(owner) {
  const rare = rareDataOf(owner);
  if (rare?.sheet) {
    slotsOf(rare.sheet, 'CSSStyleSheet').ownerNode = null;
    rare.sheet = null;
  }
  return null;
}
// A sheet owner obtains a new sheet (sheet_owners.rs: its count of them, which its engine sheet is made again for — and
// so its faces new ones: sheet_feed.rs `make`, style.rs `FaceIds`) where HTML says — a `<style>`'s block
// updated, even to the same text, and an owner inserted or removed, however deep in the subtree that moved, a shadow tree
// included, which the engine counts as it writes the tree — or one of its attributes says (`sheetAttrChanged`); what a
// script edited of the one before is gone with it. A change of the tree that renewed one asks for the cascade with its
// record (mutation.rs `record_child_list`).
// A `<link>`'s or `<style>`'s attribute that selects or obtains its sheet — HTML's attribute change steps, so here, where
// every write arrives (`setAttribute` / `setAttributeNS`, an `Attr`'s value, `attributes.setNamedItem`, a removal),
// rather than in `setAttribute` alone: the others left `<style media=print>` switched to `screen` applying nothing.
// Which attributes those are, and which of them obtain the owner a new sheet — a `<link>`'s `disabled` (its removal
// making it explicitly enabled), `rel`, `href` or `type`, a `<style>`'s `type` — is the engine's, as it stores the
// attribute (attributes.rs `STEP_SHEET`); `media` / `title` only re-select the sheet (which set it is in, whether its
// query holds), and the sheet's media list follows the attribute on the same sheet object, as Chrome's
// `sheet.media.mediaText` does. A `<link>` whose resource may be another (or newly a stylesheet: `linkResource`) is
// fetched again, its `load` fired (`maybeFireLinkLoad`). The cascade it re-selects is the engine's to mark stale as it
// stores the attribute — the cascade of the realm whose tree the owner is in, a shadow tree's its rule set moved
// (sheet_feed.rs `stale_cascade`).
function sheetAttrChanged(el, name, value, linkResource) {
  // (…its sheet's `media` and `title` follow the attribute on the same sheet object, while the owner has it)
  const sheet = ownerSheetOf(el);
  if (sheet && name === 'media') realmHooks.setSheetMedia(sheet, value == null ? '' : value);
  else if (sheet && name === 'title') slotsOf(sheet, 'CSSStyleSheet').title = value || null;
  // (…by its own realm, whichever's code changed it)
  if (linkResource) hooksWhereItIs(el)?.linkResourceChanged?.(el);
  else if (name === 'media' || name === 'type') hooksWhereItIs(el)?.linkMatchChanged?.(el);
  else if (name === 'as') hooksWhereItIs(el)?.linkAsChanged?.(el);
}
// HTML "reset" a form (§4.10.21.6), for its reset() and a reset button: a cancelable `reset` fired first — a listener
// that cancels it keeps every control as it is — then each resettable element its form owns restored to its default
// value / checkedness (the content attribute's). Not while it is already resetting (a `reset` listener's reset()).
export function resetForm(form) {
  if (elementFlag(form, FORM_LOCKED_FOR_RESET)) return;
  setElementFlag(form, FORM_LOCKED_FOR_RESET, true);
  try {
    if (fireEvent(form, new Event('reset', { __proto__: null, bubbles: true, cancelable: true }))) resetControls(form);
  } finally {
    setElementFlag(form, FORM_LOCKED_FOR_RESET, false);
  }
}
function resetControls(form) {
  // (…the built-in controls reset by the engine — their dirty values, checkedness and selectedness — answering what is
  // left: validity.rs `formReset`)
  const parts = dom.formReset(nidOf(form));
  const customElements = parts[0], fileInputs = parts[1], followers = parts[2], options = parts[3];
  // A file input's reset sets its value to '' — in filename mode, emptying its selected files.
  for (let i = 0; i < fileInputs.length; i++) { const el = fileInputs[i]; setSelectedFiles(el, newList()); }
  optionsChanged(options);
  // …then, in tree order, each select's `<selectedcontent>` following its selection, and each output reset: its value
  // mode flag the default's, its descendant text content the default value (a no-op while already in default mode).
  for (let i = 0; i < followers.length; i++) {
    const el = followers[i];
    if (isHtml(el, 'select')) runSelectednessAlgorithm(el);
    else if (liveValueOf(el) !== undefined) {
      setTextContent(el, liveValueOf(el));
      setLiveValue(el, undefined);
    }
  }
  // (…the reset an observable change, the engine's to note: validity.rs `form_reset`)
  engineWritten();
  // Now that the built-in controls are reset, each form-associated custom element's `formResetCallback` reaction is
  // enqueued, in tree order — so the callback observes the reset built-in controls (a spec-ordering the test checks
  // against an <output>); it runs as the [CEReactions] call that reset the form returns.
  for (let i = 0; i < customElements.length; i++) { const el = customElements[i]; fireCEHook(el, FORM_RESET_CALLBACK); }
}

// ARIAMixin's string members (ARIA §10.1), which an element's binding reflects as nullable strings (ARIA §6.3.2: no
// missing or invalid value default, the value not validated on get) — by name, for ElementInternals, whose are state of
// its own.
const ARIA_STRING_MEMBERS = [
  'role', 'ariaAtomic', 'ariaAutoComplete', 'ariaBusy', 'ariaChecked', 'ariaColCount', 'ariaColIndex',
  'ariaColIndexText', 'ariaColSpan', 'ariaCurrent', 'ariaDescription', 'ariaDisabled', 'ariaExpanded',
  'ariaHasPopup', 'ariaHidden', 'ariaInvalid', 'ariaKeyShortcuts', 'ariaLabel', 'ariaLevel', 'ariaLive', 'ariaModal',
  'ariaMultiLine', 'ariaMultiSelectable', 'ariaOrientation', 'ariaPlaceholder', 'ariaPosInSet', 'ariaPressed',
  'ariaReadOnly', 'ariaRelevant', 'ariaRequired', 'ariaRoleDescription', 'ariaRowCount', 'ariaRowIndex',
  'ariaRowIndexText', 'ariaRowSpan', 'ariaSelected', 'ariaSetSize', 'ariaSort', 'ariaValueMax', 'ariaValueMin',
  'ariaValueNow', 'ariaValueText', 'ariaBrailleLabel', 'ariaBrailleRoleDescription'
];
// (…the element-reference ones Element's implementation answers, below)
const ariaMembers = {};

// Reflected element references (HTML §2.6.1) — the engine's (element_references.rs): ARIA's
// `ariaActiveDescendantElement` and its seven `aria*Elements` lists, a button's command target, a popover invoker's
// popover. An element set through the IDL attribute is held by the engine, the content attribute set to "" for it;
// the getter answers the ones still valid, or the elements the content attribute's IDREFs name in the element's tree.
const ARIA_ELEMENT_REF_ATTRS = {
  ariaActiveDescendantElement: 'aria-activedescendant'
};
const ARIA_ELEMENT_REFLIST_ATTRS = {
  ariaControlsElements:     'aria-controls',
  ariaDescribedByElements:  'aria-describedby',
  ariaDetailsElements:      'aria-details',
  ariaErrorMessageElements: 'aria-errormessage',
  ariaFlowToElements:       'aria-flowto',
  ariaLabelledByElements:   'aria-labelledby',
  ariaOwnsElements:         'aria-owns'
};
const ELEMENT_REF_ATTRS = {
  ...ARIA_ELEMENT_REF_ATTRS,
  commandForElement:    'commandfor',
  popoverTargetElement: 'popovertarget'
};
// The setter steps of the reference(s) `attr`: null removes the content attribute, which forgets what was set; else
// it is set to "" and the engine holds `elements`.
// (…the attribute in no namespace, whatever one in another of its name)
function setReferencedElements(el, attr, elements) {
  if (elements === null) { removeAttributeNS(el, null, attr); return; }
  setAttributeNS(el, null, attr, '');
  dom.setReferencedElements(nidOf(el), attr, elements);
}
// The getter and setter steps of the element reference `idl` (ELEMENT_REF_ATTRS: its content attribute's).
export function referencedElementOf(el, idl) {
  return dom.referencedElements(nidOf(el), ELEMENT_REF_ATTRS[idl], false);
}
export function setReferencedElement(el, idl, value) {
  setReferencedElements(el, ELEMENT_REF_ATTRS[idl], value === null ? null : [value]);
}
for (const idl of Object.keys(ARIA_ELEMENT_REF_ATTRS)) {
  ariaMembers['get_' + idl] = (el) => referencedElementOf(el, idl);
  ariaMembers['set_' + idl] = (el, value) => setReferencedElement(el, idl, value);
}
// (…a list's getter the same frozen array while the elements it answers are the same, in the same order: the one its
// reflected target — an element, an ElementInternals — last answered for `attr`)
const referenceListCache = new InternalWeakMap();
function sameElements(a, b) {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}
function sameFrozenElements(target, attr, elements) {
  let cached = referenceListCache.get(target);
  if (cached === undefined) referenceListCache.set(target, cached = objectCreate(null));
  const last = cached[attr];
  if (last !== undefined && sameElements(last, elements)) return last;
  return cached[attr] = objectFreeze(elements);
}
for (const idl of Object.keys(ARIA_ELEMENT_REFLIST_ATTRS)) {
  const attr = ARIA_ELEMENT_REFLIST_ATTRS[idl];
  ariaMembers['get_' + idl] = (el) => {
    const elements = dom.referencedElements(nidOf(el), attr, true);
    return elements === undefined ? null : sameFrozenElements(el, attr, elements);
  };
  ariaMembers['set_' + idl] = (el, value) => setReferencedElements(el, attr, value);
}

// The SyntaxError an insertAdjacent* member throws for a position that is none of the four (Chrome's message).
function adjacentPositionError(member, position) {
  return `Failed to execute '${member}' on 'Element': The value provided ('${position}') is not one of 'beforeBegin', 'afterBegin', 'beforeEnd', or 'afterEnd'.`;
}

// `getHTML(options)` — an element's or a shadow root's: its children serialized as innerHTML's, but with the shadow
// roots the options ask for (`serializableShadowRoots` and a root's `serializable`, or one listed in `shadowRoots`) as
// `<template shadowrootmode=…>` first children; in an XML document, innerHTML's.
function getHTMLOf(node, options) {
  return isHtmlDocument(nodeDocumentOf(node)) ? serializeChildrenWithShadow(node, options) : innerHTMLOf(node);
}
// `styleSheets` — a document's or a shadow root's, the same list each time ([SameObject]): the sheet of every owner in
// it — an HTML or SVG `<style>`, an HTML `<link rel=stylesheet>`, the engine's to find as the cascade does (`sheetOwnersIn`)
// — each its own `sheet` (so `styleElement.sheet === document.styleSheets[i]`; none while a root is disconnected), in tree
// order, as the tree is at each read.
// (…its sheets found again once the tree moved: a tree generation moves on an insertion or a removal, an attribute
// write — `rel`, `disabled`, `media`, `type` — a `<style>`'s text and a parser mutation, and a `<link>`'s sheet is there
// as it is inserted)
const styleSheetListOf = sameObject('styleSheets', (root) => {
  let gen = NaN, sheets = null;
  return newStyleSheetList(() => {
    if (currentTreeGen() !== gen) {
      gen = currentTreeGen();
      sheets = styleSheetsOf(root);
    }
    return sheets;
  });
});
function styleSheetsOf(root) {
  const sheets = newList();
  for (let i = 0, list = sheetOwnersIn(root); i < list.length; i++) {
    const owner = list[i];
    const sheet = sheetOfOwner(owner);
    if (sheet) listPush(sheets, sheet);
  }
  return builtList(sheets);
}

// CSSOM View's scrolls of an element (scroll_boxes.rs `scroll_element`): a promise of the scroll's completion — an instant
// one, so resolved.
function scrolled(el, x, y, by) {
  scrollElement(el, x, y, by);
  return resolvedPromise();
}

// Element's members (generated/bindings.js): its own steps and the driver's (`setAttribute`, `innerHTMLOf`,
// `attachShadow`, …), what Node's other kinds share with it (ParentNode / ChildNode's), the arena's answers
// (geometry.rs, collections.rs) — and ARIAMixin's reflection (`ariaMembers`). No page constructs one: an element is made by
// `elementObject`, with the prototype of its interface.
registerInterface('Element', (o) => nodeObjectTypeOf(o) === NODE_ELEMENT);
// An element's attribute steps — Element's members' and its NamedNodeMap's, which run them on its element (a frame's
// map on a frame's element: its realm's steps, in its slots).
const attributeSteps = {
  attrNodeFor,
  setTrustedAttributeNode,
  getAttributeNode(el, qualifiedName) {
    const key = attrKeyOf(el, qualifiedName);
    return key === null ? null : attrNodeFor(el, key);
  },
  getAttributeNodeNS(el, namespace, localName) {
    const key = attrKeyNS(el, namespace, localName);
    return key === null ? null : attrNodeFor(el, key);
  },
  // (…an attribute of the element's, removed: Element's "remove an attribute")
  removeAttr(el, attr) {
    removeAttrKey(el, attrStoreKeyOf(attr));
    return attr;
  }
};
const Element = defineElement(Node, {
  ...ariaMembers,
  // NOT an alias for `scrollIntoView`: the "IfNeeded" variant does nothing when the box is already fully shown, and
  // CENTRES it when it is not — the alignment Blink's `ScrollAlignment::CenterIfNeeded` gives and the one CDP's
  // `DOM.scrollIntoViewIfNeeded` (so Cuprite's and Playwright's click) rides on. Measured in Chrome 151, 937-tall
  // viewport: a 34px target at document y 2000 lands the page at 1549 from anywhere out of view — the centre — and stays
  // put when it is already showing, where aligning its top would say 2000 every time. The legacy boolean argument selects
  // the alignment: `false` asks for the nearest edge instead. (ensureInView scrolls through the scrollLeft/scrollTop
  // setters, which notify per scroller.)
  scrollIntoViewIfNeeded: (el, centerIfNeeded) => ensureInView(el, !centerIfNeeded),
  get_namespaceURI: (el) => namespaceOf(el),
  get_prefix: (el) => prefixOf(el),
  get_localName: (el) => localNameOf(el),
  get_tagName: elementNameOf,
  // [SameObject, PutForwards=value]: one token list per element, its writes the `class` attribute's (so MutationObserver,
  // the cascade and `attributeChangedCallback` see a `classList.remove('hidden')`); `part`'s the same of `part` — the
  // names by which an element in a shadow tree is exposed to `::part()` outside it.
  get_classList: tokenListOf('class'),
  get_part: tokenListOf('part'),
  hasAttributes: (el) => objectKeys(attrsOf(el)).length > 0,
  // A LIVE NamedNodeMap, one per element.
  get_attributes: sameObject('attributes', (el) => liveNamedNodeMap(el, attributeSteps)),
  // (…qualified names in attribute order: a collision key mapped back to its name)
  getAttributeNames: (el) => dom.attrNames(el, false),
  getAttribute,
  getAttributeNS,
  setAttribute(el, name, value) { writeAttribute(el, ATTR_SET_BY_PAGE, name, value); },
  setAttributeNS(el, namespace, qualifiedName, value) { writeAttribute(el, ATTR_SET_NS_BY_PAGE, namespace, qualifiedName, value); },
  removeAttribute,
  removeAttributeNS,
  // (…without `force`, flipped; with it, as it says — the presence it leaves)
  toggleAttribute(el, qualifiedName, force) {
    if (!isValidAttributeLocalName(qualifiedName)) {
      throw new DOMException("Failed to execute 'toggleAttribute' on 'Element': '" + qualifiedName + "' is not a valid attribute name.", 'InvalidCharacterError');
    }
    const has = hasAttribute(el, qualifiedName);
    const next = force === undefined ? !has : force;
    if (next === has) return next;
    if (next) setAttribute(el, qualifiedName, '');
    else removeAttribute(el, qualifiedName);
    return next;
  },
  hasAttribute,
  hasAttributeNS: (el, namespace, localName) => attrKeyNS(el, namespace, localName) !== null,
  getAttributeNode: attributeSteps.getAttributeNode,
  getAttributeNodeNS: attributeSteps.getAttributeNodeNS,
  setAttributeNode: setTrustedAttributeNode,
  setAttributeNodeNS: setTrustedAttributeNode,
  removeAttributeNode(el, attr) {
    if (attrOwnerOf(attr) !== el) {
      throw new DOMException("Failed to execute 'removeAttributeNode' on 'Element': The node provided is owned by another element.", 'NotFoundError');
    }
    return attributeSteps.removeAttr(el, attr);
  },
  attachShadow,
  get_shadowRoot(el) {
    const root = shadowRootOf(el);
    return root && shadowRootMode(root) === 'open' ? root : null;
  },
  // An element's custom element registry: unset (`ceRegistryOf(el) === undefined`) it TRACKS THE NODE DOCUMENT's (the
  // global one in the live document, null in an inert one); a scoped registry or the null-registry state as it is.
  get_customElementRegistry: registryForElement,
  closest: (el, selectors) => closestSelector(el, selectors),
  matches: (el, selectors) => matchesSelector(el, selectors, 'matches'),
  webkitMatchesSelector: (el, selectors) => matchesSelector(el, selectors, 'webkitMatchesSelector'),
  // (…an element's descendants; whether its document is HTML — which lowercases the search for its HTML elements —
  // bound as the live list is made, so moving the element into an XML document does not change the list)
  getElementsByTagName(el, qualifiedName) {
    const htmlDoc = isHtmlDocument(nodeDocumentOf(el));
    return collectionFor(el, () => collectByTagName(el, qualifiedName, htmlDoc), currentEdgeGen);
  },
  getElementsByTagNameNS: (el, namespace, localName) => collectionFor(el, () => collectByTagNameNS(el, namespace, localName), currentEdgeGen),
  getElementsByClassName: (el, classNames) => collectionFor(el, () => collectByClassName(el, classNames)),
  insertAdjacentElement: (el, where, element) => insertAdjacent(el, where, element, 'insertAdjacentElement'),
  insertAdjacentText(el, where, data) {
    insertAdjacent(el, where, nodeMadeFor(nodeDocumentOf(el), NODE_TEXT, data, el), 'insertAdjacentText');
  },
  // CSSOM View's geometry: one rect per FRAGMENT (a link wrapping over two lines has two — Chrome); none for an
  // element not rendered, one for a rendered empty one (what keeps `:visible`-style probes answering true for it).
  getClientRects: (el) => madeBy(el, 'clientRects', clientRectsOf(el)),
  getBoundingClientRect(el) {
    const r = rectOf(el);
    return madeBy(el, 'clientRect', r.x, r.y, r.width, r.height);
  },
  // `checkVisibility(options)`: false for an element with no box — and, only when ASKED, for one whose `visibility` is
  // hidden (`visibilityProperty`, or its older name `checkVisibilityCSS`) or that has, or sits under, an `opacity` of 0
  // (`opacityProperty` / `checkOpacity`). Chrome: a bare `checkVisibility()` is true for a `visibility: hidden`
  // element; and false for HIDDEN content, a closed `<details>`'s (`isUnskippedNode`) — and, when asked, for what an
  // element of `content-visibility: auto` skips (`contentVisibilityAuto`; content_visibility.rs).
  checkVisibility(el, options) {
    if (!isUnskippedNode(el) || !realmHooks.generatesBox(el)) return false;
    if (options.contentVisibilityAuto && dom.inSkippedContents(nidOf(el))) return false;
    if ((options.visibilityProperty || options.checkVisibilityCSS) && visibilityHidden(el)) return false;
    if ((options.opacityProperty || options.checkOpacity) && styleEngineTransparent(el)) return false;
    return true;
  },
  // `scrollIntoView(arg)` (CSSOM View §12.4): aligned in every ancestor scrolling box (scroll_into_view.rs
  // `scroll_into_view`), each one that moves firing its own (coalesced) scroll events. The legacy boolean picks the block
  // edge — true the start, false the end — the inline axis then `nearest`. A rendering update is asked for even when
  // nothing moved (`noteScrolled`).
  scrollIntoView(el, arg) {
    const aligned = typeof arg === 'boolean' ? { block: arg ? 'start' : 'end', inline: 'nearest' } : arg;
    scrollIntoView(el, aligned.block, aligned.inline);
    dom.noteScrolled();
    return resolvedPromise();
  },
  scroll_options: (el, options) => scrolled(el, options.left, options.top, false),
  scroll_x_y: (el, x, y) => scrolled(el, x, y, false),
  scrollTo_options: (el, options) => scrolled(el, options.left, options.top, false),
  scrollTo_x_y: (el, x, y) => scrolled(el, x, y, false),
  scrollBy_options: (el, options) => scrolled(el, options.left, options.top, true),
  scrollBy_x_y: (el, x, y) => scrolled(el, x, y, true),
  // (…kept only where a browser keeps one: elsewhere 0, and a write refused)
  get_scrollTop: (el) => scrollOffsetOf(el, 1),
  set_scrollTop(el, value) { scrollElement(el, undefined, value, false); },
  get_scrollLeft: (el) => scrollOffsetOf(el, 0),
  set_scrollLeft(el, value) { scrollElement(el, value, undefined, false); },
  // The scrollable content extent — the box unioned with its descendants' (Avo's Trix body shows a "More content"
  // expander above a threshold) — and the client box, the padding box inside the border (`clientLeft` / `clientTop`
  // the border widths: geometry.rs `client_box`). The viewport's for the document's scrolling element: the idiom a
  // page asks how big the window is by (`isViewportElement`).
  // (…the viewport's in its pixels, as laid out, as its client size and the window's scroll position are)
  get_scrollWidth: (el) => (isViewportElement(el) ? laidOutExtent(documentElementOf(nodeDocumentOf(el))) : contentExtent(el)).width,
  get_scrollHeight: (el) => (isViewportElement(el) ? laidOutExtent(documentElementOf(nodeDocumentOf(el))) : contentExtent(el)).height,
  get_clientTop: (el) => clientBox(el).top,
  get_clientLeft: (el) => clientBox(el).left,
  get_clientWidth: (el) => (isViewportElement(el) ? viewportSize().width : clientBox(el).width),
  get_clientHeight: (el) => (isViewportElement(el) ? viewportSize().height : clientBox(el).height),
  // The effective zoom — what its client rects are scaled by, and its other geometry is not.
  get_currentCSSZoom: cssZoomOf,
  get_children: childrenOf,
  get_firstElementChild: firstElementChildOf,
  get_lastElementChild: lastElementChildOf,
  get_childElementCount: childElementCountOf,
  prepend: parentNodePrepend,
  append: parentNodeAppend,
  replaceChildren: parentNodeReplaceChildren,
  moveBefore: parentNodeMoveBefore,
  querySelector: (el, selectors) => selectFirst(el, selectors),
  querySelectorAll: matchesFor,
  get_previousElementSibling: previousElementSiblingOf,
  get_nextElementSibling: nextElementSiblingOf,
  before: childNodeBefore,
  after: childNodeAfter,
  replaceWith: childNodeReplaceWith,
  remove: childNodeRemove,
  // (…the slot it is assigned to, of an open shadow tree only: one in a closed tree is not observable)
  get_assignedSlot: (el) => findSlotForSlottable(el, true),
  setHTML,
  appendHTML,
  prependHTML,
  setHTMLUnsafe(el, html, options) { unsafely(setHTML, 'Element setHTMLUnsafe', el, html, options); },
  appendHTMLUnsafe(el, html, options) { unsafely(appendHTML, 'Element appendHTMLUnsafe', el, html, options); },
  prependHTMLUnsafe(el, html, options) { unsafely(prependHTML, 'Element prependHTMLUnsafe', el, html, options); },
  streamHTML,
  streamAppendHTML,
  streamPrependHTML,
  streamHTMLUnsafe(el, options) { return streamUnsafely(streamHTML, 'Element streamHTMLUnsafe', el, options); },
  streamAppendHTMLUnsafe(el, options) { return streamUnsafely(streamAppendHTML, 'Element streamAppendHTMLUnsafe', el, options); },
  streamPrependHTMLUnsafe(el, options) { return streamUnsafely(streamPrependHTML, 'Element streamPrependHTMLUnsafe', el, options); },
  ...childHTMLMembers,
  getHTML: getHTMLOf,
  get_innerHTML: innerHTMLOf,
  set_innerHTML(el, html) { setInnerHTML(el, trustedLegacyInput(el, html, 'Element innerHTML')); },
  get_outerHTML: outerHTMLOf,
  set_outerHTML(el, html) { setOuterHTML(el, trustedLegacyInput(el, html, 'Element outerHTML')); },
  insertAdjacentHTML(el, position, html) { insertAdjacentHTML(el, position, trustedLegacyInput(el, html, 'Element insertAdjacentHTML')); },
  requestFullscreen,
  // Pointer capture (Pointer Events §10.2) of the mouse pointer the driver plays — the engine's (pointer.rs), which targets
  // its events at the element from its next one on.
  setPointerCapture: (el, pointerId) => dom.setPointerCapture(el, pointerId),
  releasePointerCapture: (el, pointerId) => dom.releasePointerCapture(el, pointerId),
  hasPointerCapture: (el, pointerId) => dom.hasPointerCapture(el, pointerId),
  // Web Animations: a real animation, whose value the same model reports as a CSS one's (web-animations.js).
  animate: realmMember('animate', (el, keyframes, options) => animateElement(el, keyframes, options)),
  getAnimations: (el, options) => animationsForElement(el, options),
  computedStyleMap: (el) => computedStyleMapOf(el),
  // (…Fullscreen's, which are IDL attributes only: no content attribute is one)
  installEventHandlers: installEventHandlerAttrs
});

// HTMLOrSVGElement's members (`dataset`, `nonce`, `autofocus`, `tabIndex`, `focus`, `blur`), ElementCSSInlineStyle's
// `style` and GlobalEventHandlers' `on*` — what HTMLElement, SVGElement and MathMLElement share (generated/bindings.js
// installs each onto its interface: an element in no such namespace has none of them, Chrome's `'onclick' in` false —
// nor their content attributes, which are the engine's: event_handlers.rs).
// The reflected members the engine answers (reflect.rs `elementReflection`), each said beside its getter below.
const HIDDEN_STATES = [false, true, 'until-found'];
const htmlOrForeignElementMembers = {
  get_dataset: sameObject('dataset', newDataset),
  // `nonce` is the [[CryptographicNonce]] slot, not the content attribute: the setter writes only the slot (the
  // attribute stays as it was — html/dom reflection.js), which a `setAttribute('nonce', …)` keeps in sync and the
  // connection step fills when it hides the attribute (CSP nonce hiding); until written, the attribute is the value —
  // the engine's (nonce.rs).
  get_nonce: (el) => dom.nonce(el),
  set_nonce(el, value) { dom.setNonce(el, value); },
  // `tabIndex` reflects `tabindex` as a long; its default is 0 for an HTML a, area, button, frame, iframe, input,
  // object, select or textarea, an SVG a, and a summary that is its details' summary (HTML "tabIndex") — and for an audio
  // or video, with `controls` or without, which the text's list leaves out and Chrome 159 and Firefox 162 answer 0 for — -1
  // for anything else.
  get_tabIndex: (el) => dom.elementReflection(el, REFLECT_TAB_INDEX),
  focus: (el, options) => focusMethod(el, options),
  blur: (el) => dom.unfocusingSteps(nidOf(el)),
  get_style: (el) => inlineStyleOf(el),
  get_attributeStyleMap: (el) => attributeStyleMapOf(el),
  installEventHandlers: installEventHandlerAttrs
};

// HTMLElement's members (generated/bindings.js), which dom-class-aliases.js installs onto HTMLElement.
registerInterface('HTMLElement', (o) => nodeObjectTypeOf(o) === NODE_ELEMENT && namespaceOf(o) === HTML_NS);
// …and HTMLUnknownElement: an HTML element of a name with no interface — not a known one, nor a valid custom element
// name — or a custom element whose construction failed ("failed": upgraded, neither precustomized nor custom).
registerInterface('HTMLUnknownElement', (o) => {
  if (nodeObjectTypeOf(o) !== NODE_ELEMENT || namespaceOf(o) !== HTML_NS) return false;
  const name = localNameOf(o);
  return !KNOWN_HTML_TAGS.has(name) && !isValidCustomElementName(name) ||
    hasState(o, STATE_UPGRADED) && !hasState(o, STATE_PRECUSTOMIZED | STATE_CUSTOM);
});
export const htmlElementMembers = {
  ...htmlOrForeignElementMembers,
  // `translate` is an INHERITED enumerated attribute: an element with no valid one of its own takes its nearest
  // ancestor's, yes at the root. ASCII case-insensitive ('yeſ' is no yes).
  get_translate: (el) => dom.elementReflection(el, REFLECT_TRANSLATE),
  set_translate(el, value) { setAttribute(el, 'translate', value ? 'yes' : 'no'); },
  // `hidden` is 'until-found' in the Hidden Until Found state, true in the Hidden state, false with no attribute; the
  // setter's falsy values — false, '', null, 0, NaN — remove it, and any other value but 'until-found' makes it ''.
  get_hidden: (el) => HIDDEN_STATES[dom.elementReflection(el, REFLECT_HIDDEN)],
  set_hidden(el, value) {
    if (typeof value === 'string' && asciiLower(value) === 'until-found') setAttribute(el, 'hidden', 'until-found');
    else if (value === false || value === '' || value === null || value === 0 || numberIsNaN(value)) removeAttribute(el, 'hidden');
    else setAttribute(el, 'hidden', '');
  },
  click: (el) => clickElement(el),
  // The assigned access key's label, '' when none is: a key is assigned only for a single code point (a multi-token
  // `"s 0"` assigns none in browsers — access-key-label), and the modifier is the platform's, so `Alt+`.
  get_accessKeyLabel: (el) => dom.elementReflection(el, REFLECT_ACCESS_KEY_LABEL),
  get_draggable: (el) => isDraggable(el),
  set_draggable(el, value) { setAttribute(el, 'draggable', value ? 'true' : 'false'); },
  // (…inherited where the element states neither true nor false)
  get_spellcheck: (el) => dom.elementReflection(el, REFLECT_SPELLCHECK),
  set_spellcheck(el, value) { setAttribute(el, 'spellcheck', value ? 'true' : 'false'); },
  // 'false' when this element's writing suggestions are off — its own `writingsuggestions` false, or, with none (or
  // an invalid one), its nearest ancestor's that is true or false — 'true' otherwise.
  get_writingSuggestions: (el) => dom.elementReflection(el, REFLECT_WRITING_SUGGESTIONS),
  // The autocapitalization hint's keyword and whether autocorrection is on: an element's own, else — a form control's
  // — its form owner's.
  get_autocapitalize: (el) => dom.elementReflection(el, REFLECT_AUTOCAPITALIZE),
  get_autocorrect: (el) => dom.elementReflection(el, REFLECT_AUTOCORRECT),
  set_autocorrect(el, value) { setAttribute(el, 'autocorrect', value ? 'on' : 'off'); },
  // The text "as rendered" (rendered.rs: visible only, whitespace collapsed, line breaks from `<br>` and blocks) —
  // its descendant text content when it is not being rendered.
  get_innerText: (el) => realmHooks.innerText(el),
  // HTML "set the inner text" and "set the outer text": the element's children, or the element itself, replaced by the
  // value's rendered text fragment — its runs Text, its line breaks `<br>` — and, for the latter, the Text on either
  // side merged with what came in: the engine's (text_setters.rs).
  set_innerText: setInnerText,
  get_outerText: (el) => realmHooks.innerText(el),
  set_outerText(el, value) {
    const made = dom.setOuterText(nidOf(el), value, CHANGE_STEPS);
    if (made === false) {
      throw new DOMException("Failed to set the 'outerText' property on 'HTMLElement': The element has no parent.", 'NoModificationAllowedError');
    }
    if (made !== undefined) finishChanges(made, 1);
  },
  // HTML `attachInternals()`: a DEFINED autonomous custom element's ElementInternals, once — its definition its own
  // registry's (a customized built-in, with an is value, refused with the rest), the internals its definition disables
  // as `disabledFeatures` said them when it was defined.
  attachInternals: realmMember('attachInternals', (el) => {
    dom.checkAttachInternals(el, internalsAttached(el) !== null);
    return (rareDataOf(el, true).internals = new ElementInternals(PLATFORM, el));
  }),
  // The Popover API (popover.js): a UA `:popover-open` state (no attribute backs it), flipped with `beforetoggle` /
  // `toggle`.
  showPopover,
  hidePopover,
  togglePopover,
  // `popover` reflects its attribute limited to the known values: null with none, 'manual' for an invalid one.
  // CSSOM View's offsets (geometry.rs `offsets`): the border-box size; the offsetParent — the nearest positioned
  // ancestor or the body, or a static element's nearest td / th / table, null for the body, the root and a fixed box —
  // and the position from its padding edge (a static body's: the document's), in layout space, which no scroll or
  // transform moves. An element with no box — not rendered, `display: contents`, a light child no slot takes — has
  // none of it: null and 0s.
  get_offsetParent: (el) => offsetsOf(el).parent,
  get_offsetTop: (el) => offsetsOf(el).top,
  get_offsetLeft: (el) => offsetsOf(el).left,
  get_offsetWidth: (el) => offsetsOf(el).width,
  get_offsetHeight: (el) => offsetsOf(el).height,
  // `contentEditable` is `contenteditable`'s state — 'inherit' with none or an invalid one — and the setter takes
  // only those four keywords, ASCII case-insensitively: 'inherit' removes it, anything else is a SyntaxError.
  get_contentEditable: (el) => reflectEnum(el, 'contenteditable', REFLECT_KEYWORDS_CONTENT_EDITABLE),
  set_contentEditable(el, value) {
    const k = asciiLower(value);
    if (k === 'inherit') removeAttribute(el, 'contenteditable');
    else if (k === 'true' || k === 'false' || k === 'plaintext-only') setAttribute(el, 'contenteditable', k);
    else throw new DOMException("Failed to set the 'contentEditable' property on 'HTMLElement': The value provided ('" + value + "') is not one of 'true', 'false', 'plaintext-only', or 'inherit'.", 'SyntaxError');
  },
  get_isContentEditable: (el) => isContenteditable(el)
};

registerInterface('SVGElement', (o) => nodeObjectTypeOf(o) === NODE_ELEMENT && namespaceOf(o) === SVG_NS);
// SVGElement's: an SVG element's `className` an SVGAnimatedString reflecting `class` ([SameObject]), and the nearest
// `<svg>` ancestor its owner and its viewport's element — null for the outermost one.
export const svgElementMembers = {
  ...htmlOrForeignElementMembers,
  get_className: svgAnimatedStringOf('className', 'class'),
  get_ownerSVGElement: svgAncestorOf,
  get_viewportElement: svgAncestorOf
};

// MathMLElement's are only the ones it shares.
registerInterface('MathMLElement', (o) => nodeObjectTypeOf(o) === NODE_ELEMENT && namespaceOf(o) === MATHML_NS);
export const mathMLElementMembers = htmlOrForeignElementMembers;

// `draggable`'s value — the engine's (reflect.rs `draggable`): the attribute's true or false, else true for an `<img>`
// and an `<a>` with an href. An HTML element's alone (HTMLElement's member): no other is ever dragged.
const isDraggable = (el) => dom.elementReflection(el, REFLECT_DRAGGABLE);

// A button's command (HTML §4.10.6), the engine's (activation.rs `buttonCommand`): its `command` attribute's keyword —
// one of the built-in commands, ASCII case-insensitive; a custom one (`--` and more) as it is written; '' for a missing
// or unknown one.
export const buttonCommand = (button) => dom.buttonCommand(button);
// HTML button activation for a command or popover invoker, which each click path runs for its activation target when
// that did not submit or reset its form — what it does the engine's to say (activation.rs `invokerAction`): a `<button
// commandfor>` fires a cancelable `command` CommandEvent at its target, the invoker its source, and, uncanceled and the
// target still connected, the built-in command's steps on a popover or a dialog; a popover invoker shows, hides or
// toggles its popover by its action.
export function invokerActivation(invoker, eventTarget) {
  const made = dom.invokerAction(invoker, eventTarget);
  if (made === undefined) return;
  const kind = made[0], target = made[1], command = made[2], action = made[3];
  if (kind === INVOKE_POPOVER_TARGET) {
    popoverTargetSteps(target, action, invoker);
    return;
  }
  const event = new CommandEvent('command', { __proto__: null, cancelable: true, source: invoker, command });
  fireEvent(target, event);
  if (eventState(event).canceled || !isConnected(target)) return;
  if (kind === INVOKE_POPOVER_COMMAND) popoverTargetSteps(target, action, invoker);
  else if (kind === INVOKE_DIALOG_COMMAND) dom.dialogCommand(target, command, invoker);
}

// HTMLOrSVGElement's `dataset`: the element's DOMStringMap.
function newDataset(el) {
  const map = new DOMStringMap(PLATFORM);
  slotsOf(map, 'DOMStringMap').element = el;
  return map;
}

// Where a point of the viewport is from the corner of an element's padding edge (its border box, past its left and top
// borders), whatever transforms both — a mouse event's offset (events.js, which imports none of the layout, asks through this
// hook). An inline's the block it is laid out
// in: a non-replaced inline box has no padding edge of its own to measure from (Chrome's and Firefox's,
// MouseEvent-prototype-offsetX-offsetY: a span's offset from its container's; an `<img>`'s its own) — the engine's to
// say (scroll_boxes.rs `padding_edge_box`).
realmHooks.paddingEdgeOffset = (el, x, y) => {
  const box = styleEnginePaddingEdgeBox(el);
  return paddingEdgeOffset(box, x, y, box !== el);
};

// The legacy platform objects a `<form>` and a `<select>` are, as html-forms.js makes them of their members (their
// special operations' steps there, `legacyHTMLFormElement` / `legacyHTMLSelectElement`): each element the Proxy made of
// it, which the node's handle is too. A form's are its controls by index and by `name` / `id` — `form.foo`,
// `el.form.foo` (Redmine's column-mover reads `this.form.selected_columns`) — over its prototype's members,
// [LegacyOverrideBuiltIns] (a control named "submit" shadows `form.submit`), and a select's its options by index.
const legacyElementObjects = { __proto__: null, form: null, select: null };
export function setLegacyElementObject(localName, make) {
  legacyElementObjects[localName] = make;
}
function legacyElementObject(target, make) {
  const proxy = make(target);
  stampNodeProxy(proxy, target);   // (…the node a script holds is the Proxy — its handle's too)
  if (dom) dom.setNodeObject(proxy);
  return proxy;
}
// HTML's form-associated elements: the listed ones, `<img>`, and a form-associated custom element (whose definition says
// `static formAssociated = true`) — HTML elements each, the engine's to say (element_state.rs `is_form_associated`) —
// what a form's named access, and an inline handler's scope chain, take a form owner of.
const isFormAssociated = (el) => dom.isFormAssociated(nidOf(el));
const FORM_NAMED_VALUES = new InternalSet();   // name/id values seen on a form-associatable element — gates the O(document) candidate scan
const formNamedLists = new InternalWeakMap();   // form → Map(name → live NodeList): [SameObject] for repeated `form.<radio>`

// `fieldset.elements` membership: the listed-element DESCENDANTS of the fieldset
// (including nested fieldsets and their controls), in tree order — rooted at the
// fieldset, not by form owner (HTMLFieldSetElement.elements is a plain HTMLCollection) — the engine's
// (element_state.rs `fieldset_listed`).
export function fieldsetControlElements(fieldset) {
  return dom.fieldsetListed(nidOf(fieldset));
}

// HTML form named getter — the engine's (element_state.rs `form_named_item`, which keeps the form's past names map):
// one named element of `name`, or the past names map's; several → a cached [SameObject] live RadioNodeList over them
// (`form_named`, in the form's tree — its root's, a shadow root's for a shadow-resident form, or its own subtree's
// detached); else undefined. Gated by FORM_NAMED_VALUES so a name no element has ever had is O(1) — as the window's
// named access is — since every property read of a form asks first ([LegacyOverrideBuiltIns], rule 3); the engine
// keeps what it finds until the tree next changes.
export function formNamedItem(form, name) {
  // (…the gate and the lists of the realm whose document the form is in, where its controls' names are registered —
  // whichever realm's object the form is)
  // (…asked only once a node of this realm's has left its arena: a form's named getter runs in the realm that made the
  // form — its legacy object's handler is that realm's — whose nodes start in its arena (`nodesAbroad`))
  if (nodesAbroad) {
    const realm = foreignRealmOf(form);
    if (realm !== null) return realm.formNamedItem(form, name);
  }
  if (!FORM_NAMED_VALUES.has(name)) return undefined;
  const item = dom.formNamedItem(nidOf(form), name);
  if (item !== true) return item ?? undefined;
  let lm = formNamedLists.get(form);
  if (!lm) formNamedLists.set(form, lm = new InternalMap());
  let nl = lm.get(name);
  if (!nl) { nl = liveRadioNodeList(() => dom.formNamed(nidOf(form), name)); lm.set(name, nl); }
  return nl;
}

// Per-interface element prototypes (HTMLButtonElement.prototype, …), so each
// tag-specific IDL member lives on the interface that owns it — `'readOnly' in
// button` is false and `getOwnPropertyDescriptor(HTMLTemplateElement.prototype,
// 'shadowRootMode')` is the descriptor (both spec). An element is BORN with its
// interface's prototype: `createElementNode` constructs it with a `new.target` whose
// `prototype` is the interface's (`Reflect.construct` reads nothing else of it), keyed
// on the namespace and the tag here (installDomClassAliases fills it). Swapped in afterwards, the
// prototype cost every element a map transition V8 resolves in its runtime — a
// tenth of a page's DOMParser parse. The target is a function of its own, never the
// interface class: V8 caches the map it derives for a `new.target` only while that
// function's initial map is the allocating constructor's, and an interface a custom
// element's `super()` has constructed through holds one of its own — every element
// would then get a fresh map. Per-tag maps don't regress the hot read paths: they
// read OWN fields, whose offsets are identical across tags.
const ELEMENT_TARGETS = new InternalMap(), SVG_ELEMENT_TARGETS = new InternalMap();
export function registerTagTarget(namespace, tag, proto) {
  const target = function () {};
  target.prototype = proto;
  (namespace === SVG_NS ? SVG_ELEMENT_TARGETS : ELEMENT_TARGETS).set(tag, target);
}
// …and an SVG tag's registered as an element of it is first made, its interface made with it (dom-class-aliases.js:
// SVG's interfaces are made as a realm first needs them) — `make(tag)`, which registers it where the tag has one.
let makeSvgTagTarget = null;
export function registerLazyTagTargets(namespace, make) {
  if (namespace === SVG_NS) makeSvgTagTarget = make;
}
function svgTagTarget(tag) {
  const target = SVG_ELEMENT_TARGETS.get(tag);
  if (target !== undefined) return target;
  makeSvgTagTarget(tag);
  return SVG_ELEMENT_TARGETS.get(tag);
}
// …and the prototype of the interface a custom element — an HTML element — of local name `localName` is made with:
// its tag's for a customized built-in, HTMLElement's for an autonomous one. What its author's class chain defines
// lies above it.
export function customElementInterfaceOf(localName) {
  return (ELEMENT_TARGETS.get(localName) || NAMESPACE_TARGETS.html).prototype;
}
// …and the interfaces an element with no tag interface of its own is made with, by namespace (dom-class-aliases.js
// registers them): HTMLElement for a known HTML name with none and for a valid custom element name not defined yet,
// HTMLUnknownElement for any other HTML name, SVGElement, MathMLElement.
const NAMESPACE_TARGETS = {};
export function registerNamespaceTargets(protos) {
  for (let i = 0, list = objectEntries(protos); i < list.length; i++) {
    const key = list[i][0], proto = list[i][1];
    const target = function () {};
    target.prototype = proto;
    NAMESPACE_TARGETS[key] = target;
  }
}
// An element (`elementObject`) with the prototype of its interface: an HTML
// element whose local name is its canonical (lowercase) tag takes its tag's, an SVG one whose local name is one of SVG's
// (case and all: `linearGradient`) its, and any other its namespace's — an HTML one HTMLElement or HTMLUnknownElement
// (`createElementNS(HTML_NS, 'DIV')` is unknown), an SVG one SVGElement, a MathML one MathMLElement — and one in no
// namespace of those an Element.
export function createElementNode(tagName, ns = HTML_NS, localName = undefined, prefix = null) {
  let target;
  if (ns === HTML_NS) {
    // (…by its local name, case and all — an XML parse's `<h:form>` is a form, a `createElementNS(HTML_NS, 'DIV')` none)
    const name = localName === undefined ? asciiLower(String(tagName)) : localName;
    target = ELEMENT_TARGETS.get(name) ||
      (KNOWN_HTML_TAGS.has(name) || stringIndexOf(name, '-') !== -1 && isValidCustomElementName(name)
        ? NAMESPACE_TARGETS.html : NAMESPACE_TARGETS.htmlUnknown);
  } else if (ns === SVG_NS) {
    target = svgTagTarget(localName === undefined ? tagName : localName) || NAMESPACE_TARGETS.svg;
  } else if (ns === MATHML_NS) {
    target = NAMESPACE_TARGETS.mathml;
  }
  return elementObject(target ?? Element, tagName, ns, localName, prefix);
}
// Gate the form named-property lookup: record any name/id value seen on a
// form-associatable element, so `form.<unregistered>` is O(1) (a Set miss) and
// never walks the document. The form Proxy's traps resolve existence + value
// live against the tree (formNamedItem) — never frozen into a
// getter — so the value is always current, a control associated via `form="…"`
// outside the form subtree is found, same-named controls yield a RadioNodeList,
// and a cross-realm-adopted control still resolves.
function registerFormName(el, value) {
  if (value && isFormAssociated(el)) FORM_NAMED_VALUES.add(value);
}

// A form-associated custom element's form owner (HTML "reset the form owner") and disabled state re-derived — the
// engine's (ce_reactions.rs `ceFormStateReset`), which enqueues its formAssociatedCallback(newOwner) or
// formDisabledCallback(isDisabled) where either is another than its callbacks were last told, so the overlapping
// upgrade / connect seams enqueue nothing twice. A reset of its owner also registers its name and id for the form named
// getter: the parse-time registerFormName ran before the element was form-associated, so an element upgraded after the
// parse would be missing from formNamedItem. What either changes of the live form.elements / fieldset.elements
// collections and the form named getter is no tree mutation, so the settle generation moves for their caches (the
// explicit `customElements.upgrade()` path, which no parse or insertion bumps): the engine's for a new owner, the
// bindings' for a name.
function resetFormStateOf(el, which) {
  if (!isFormAssociatedCustomElement(el)) return;
  let changed = false;
  if (which & FACE_FORM_OWNER) {
    const named = attrsOf(el).form;
    if (named != null) formNamingCustoms = true;
    const nm = attrsOf(el).name, id = attrsOf(el).id;
    if (nm && !FORM_NAMED_VALUES.has(nm)) { FORM_NAMED_VALUES.add(nm); changed = true; }
    if (id && !FORM_NAMED_VALUES.has(id)) { FORM_NAMED_VALUES.add(id); changed = true; }
  }
  // (…a new owner the engine's to note — ce_reactions.rs `reset_form_state` — and a name the form's named getter has
  // newly, the bindings')
  resetCustomElementFormState(el, which);
  engineWritten();
  if (changed) bumpSettleGen(false, el);
}
const resetCustomElementFormOwner = (el) => resetFormStateOf(el, FACE_FORM_OWNER);
setFormAssociatedReset((el) => resetFormStateOf(el, FACE_FORM_OWNER | FACE_DISABLED_STATE));
// A select's `<selectedcontent>` elements made to show its selection (custom-elements.js `updateSelectedContent`): the
// engine's clones in place of their children, the copies' cloning steps and the changes finished — or, of a `multiple`
// select, the copies whose selectedness follows their options'.
setSelectedContentUpdater((select, content) => {
  const made = dom.updateSelectedContent(nidOf(select), content, CHANGE_STEPS);
  if (made === undefined) {
    throwCloneException();
    return;
  }
  if (typeof made[0] !== 'number') {
    optionsChanged(made);
    engineWritten();
    return;
  }
  // (…the copies' upgrades, queued as they were made: ahead of the reactions of what they take the place of)
  const copiesEnd = 1 + 3 * made[0];
  upgradeCopies(made, 1, copiesEnd);
  for (let i = 1; i < copiesEnd; i += 3) {
    bindingsCloningSteps(made[i], made[i + 1], made[i + 2]);
    if (isHtml(made[i + 1], 'select')) finalizeSelectOptions(made[i + 1], FINALIZE_CLONED);
  }
  finishChanges(made, copiesEnd);
  throwCloneException();
});

// A form-associated custom element's owner or disabled state can also change through an attribute: its own `form`
// re-points its owner, a `disabled` — its own, or a `<fieldset>`'s — flips the disabled state of those it bears on (the
// engine's: `ceDisabledReset`), and an `id` re-points those whose `form` names it. None asks anything of a page with
// no form-associated custom element (rule 3).
function resetFormAssociatedOwnersForAttr(el, attrName) {
  if (!hasFormAssociatedCustomElements()) return;
  if (attrName === 'form') {
    resetCustomElementFormOwner(el);
  } else if (attrName === 'disabled') {
    resetDisabledStatesFrom(el);
    engineWritten();
  } else if (attrName === 'id' && formNamingCustoms) {
    idsChanged(el);
  }
}

// HTML: "an element with an ID is inserted into or removed from the Document, or its ID changes" — the form-associated
// custom elements whose `form` attribute names their form owner reset it (formAssociatedCallback where it changed — the
// engine's, which knows the owner each was last told, and in a document walks the tree only where an id such an
// attribute names is another element's now: ce_reactions.rs `ce_form_owners_reset`), those in the tree of `node`, the
// element it was or its parent: a `form="f"` parsed before its `<form id=f>` is owned by it once that is, and by none
// once an element of that id comes before it or the form goes. Run as the change ends — the parser's has an element
// queue of its own — and only once a form-associated custom element has had a `form` attribute (`formNamingCustoms`),
// so a page with none asks nothing.
let formNamingCustoms = false;
function idsChanged(node) {
  const ce = ceEnter();
  try {
    resetFormOwnersNamedIn(rootNodeOf(node));
    engineWritten();
  } finally { ceLeave(ce); }
}

// Window named properties: `window.<id>` / bare `<id>` resolve to the element with that id, and `<name>` to a
// name-exposed element (a, area, embed, form, frame[set], iframe, img, object, applet) — the window's named properties
// object's (Web IDL §3.7.4, WindowProperties: window.js), on the global's prototype chain under Window.prototype, so
// real globals (`document`, `location`, framework vars) — own properties of the global, or Window.prototype's members —
// always win, and only an unresolved bare identifier reaches the named lookup. Live: `'x' in window` is false again once
// the element is removed, or where it lives in a shadow tree or another document (shadow-dom's
// window-named-properties-00x).
//
// Perf (rule 3): the engine is asked (`windowNamedLookup`) only for a name registered as an id/name, so an
// undefined-global read (feature detection like `typeof Foo`) costs one lookup — never a document walk; and one never
// seen as a `name` is looked up by id alone, from the engine's id map. The cascade/find hot path reads element fields,
// not globals, so it never touches this chain.
const WINDOW_NAMED_PROPS = { __proto__: null };
const WINDOW_NAME_VALUES  = new InternalSet();   // …of those, the values seen as a window-named element's `name` (gates the walk)

// HTML's named access on the Window object: the named objects of the window with the name — the engine's
// (collections.rs `window_named`) — a navigable among them its container's WindowProxy, the first made (the
// child realm's global, so `eventListenerGlobalObject.Object` reaches its intrinsics; an iframe matched by its `id`
// alone is the element, `window.<iframeId>.contentWindow` working as in Chrome); else the one element, or a live
// HTMLCollection of them all.
function windowNamedObjects(doc, name, kind) {
  return dom.windowNamed(nidOf(doc), name, kind);
}
function windowNamedLookup(name) {
  const doc = globalThis.document;
  if (!doc) return undefined;
  const byName = WINDOW_NAME_VALUES.has(name), child = childNavigableNamed(name);
  if (child !== null) return child;
  const kind = byName ? WINDOW_OBJECTS : WINDOW_IDS;
  const objects = windowNamedObjects(doc, name, kind);
  if (objects.length <= 1) return objects[0];
  return namedCollection(doc, 'window', name, () => windowNamedObjects(doc, name, WINDOW_NAME_VALUES.has(name) ? WINDOW_OBJECTS : WINDOW_IDS));
}

// The WindowProxy of the first document-tree child navigable whose target name is `name`, null for none: what the window's
// named access answers before its elements, and all that another origin's WindowProxy of this window does.
function childNavigableNamed(name) {
  const doc = globalThis.document;
  if (!doc || !WINDOW_NAME_VALUES.has(name) || isDiscarded()) return null;
  for (let i = 0, list = windowNamedObjects(doc, name, WINDOW_NAVIGABLES); i < list.length; i++) {
    const cw = frameContentWindow(list[i]);
    if (cw) return cw;
  }
  return null;
}
realmHooks.childNavigableNamed = childNavigableNamed;

// The document's document-tree child navigables' containers — its HTML <iframe>s and <frame>s, in the order they were
// inserted (an `IFRAME` made by createElementNS, an HTMLUnknownElement, or another namespace's `iframe`, is none; nor is
// one in a shadow tree) — the engine's (navigables.rs), the first `limit` of them where it is given — which back `window[n]`,
// `window.length` and `window.frames`: none of a window whose browsing context is gone.
export function childNavigableContainers(limit) {
  const d = globalThis.document;
  return d && !isDiscarded() ? dom.childNavigables(nidOf(d), limit) : EMPTY_NODES;
}
// What the window's named properties object (window.js: WindowProperties, generated) answers: the window's named
// property `name`, null for none — asked of the engine only for a name an element was ever seen with.
export function windowNamedProperty(name) {
  return WINDOW_NAMED_PROPS[name] === true ? windowNamedLookup(name) ?? null : null;
}
// …and its index-th child navigable's WindowProxy, null for none: what the global's own property of that index is
// (window_indices.rs), and what another realm's WindowProxy of this window asks.
export function childNavigableWindow(index) {
  const containers = childNavigableContainers(index + 1);
  return index < containers.length ? frameContentWindow(containers[index]) ?? null : null;
}
realmHooks.childNavigableWindow = childNavigableWindow;

// An element's local name where it is an HTML element — what the named properties of a window and a document ask (an
// `IFRAME` createElementNS makes, or another namespace's `form`, is none of theirs) — else null.
const htmlName = (el) => (namespaceOf(el) === HTML_NS ? localNameOf(el) : null);
// …and a frame's target name, the one it gave itself (`window.name`): its window's named access finds it by that too.
hostSteps.registerNavigableName = function (value) {
  if (!value) return;
  WINDOW_NAME_VALUES.add(value);
  WINDOW_NAMED_PROPS[value] = true;
};

// Single entry point for every name/id attribute-write path: a control's name/id gates its form's named access
// (FORM_NAMED_VALUES / formNamedItem), and the window's and the document's named properties (WINDOW_NAMED_PROPS,
// DOC_NAMED_PROPS) the gates the engine says it arms (collections.rs `namedGates`) — only a name a lookup may find, so
// a gate stays a tight O(1) disqualifier (rule 3). Just the name: existence and value are resolved live against the
// current document, never frozen into a getter.
// (…the gates of the realm whose document the element is in — whichever realm's method set the name: another realm's
// `setAttribute` on a frame's element, a frame's script on its parent's — as `frameDocument.x` reads them)
function registerNamedAccess(el, attrName, value) {
  if (!value) return;
  const realm = foreignRealmOf(el);
  if (realm !== null) {
    inRealm(realm, 'registerNamedAccess', el, attrName, value);
    return;
  }
  registerFormName(el, value);
  const gates = dom.namedGates(nidOf(el), attrName === 'name');
  if (gates & GATE_WINDOW) {
    WINDOW_NAMED_PROPS[value] = true;
    if (attrName === 'name') WINDOW_NAME_VALUES.add(value);
  }
  if (gates & GATE_DOCUMENT) {
    DOC_NAMED_PROPS[value] = true;
    if (!docNamedPropsSeen) {
      docNamedPropsSeen = true;
      readDocumentNames();
    }
  }
}
NATIVE_REALM.registerNamedAccess = registerNamedAccess;
NATIVE_REALM.formNamedItem = formNamedItem;
// …and an element's names, where another realm registered them: one adopted or imported into this realm's document.
function registerNamesOf(el) {
  const attrs = attrsOf(el);
  if (objectHasOwn(attrs, 'id')) registerNamedAccess(el, 'id', attrs.id);
  if (objectHasOwn(attrs, 'name')) registerNamedAccess(el, 'name', attrs.name);
}

// Document named properties (HTML §3.1.6, [LegacyOverrideBuiltIns]): `document.<name>` / `document.<id>` resolve to a
// named element in the document tree — by `name` an exposed embed / object, a form, an iframe or an img, by `id` an
// exposed object or an img that also has a non-empty `name` — the engine's (collections.rs `document_named`,
// `document_names`: "exposed" an embed / object with no embed / object ancestor, as the WPT nameditem cases have it).
// One element is the value — a single iframe's its WindowProxy — several a live HTMLCollection in tree order. Every
// document is a legacy platform object of these (`documentObject`, made as it is constructed), its names read live —
// one whose element is removed or renamed is gone at once — and seen over its prototype chain's members: an
// `<img name=forms>` is `document.forms`, as Chrome and Firefox have it; an XMLDocument has none in either. Gated by DOC_NAMED_PROPS, the names ever seen on
// an element the engine says one may be found by (`registerNamedAccess`), so a read of any other name costs one lookup.
let docNamedPropsSeen = false;
const DOC_NAMED_PROPS = { __proto__: null };   // names ever seen as a doc-supported name/id (gates the lookup scan)

// The document's named elements with the name, in tree order — the engine's (collections.rs `document_named`).
function docNamedElements(doc, name) {
  return dom.documentNamed(nidOf(doc), name);
}

function documentNamedLookup(doc, name) {
  if (DOC_NAMED_PROPS[name] !== true || isXMLDocumentObject(doc)) return null;
  const els = docNamedElements(doc, name);
  if (els.length === 0) return null;
  if (els.length === 1) {
    const el = els[0];
    if (htmlName(el) === 'iframe') { const cw = frameContentWindow(el); if (cw) return cw; }
    return el;
  }
  return namedCollection(doc, 'document', name, () => docNamedElements(doc, name));
}
// The live HTMLCollection of `doc`'s elements of a name, `read`, as one of its named getters (`of`: the window's, the
// document's, `document.all`'s) answers with it: one per name, as Chrome's and Firefox's (`document.all.b ===
// document.all.b`), live as an id or a name is written as well.
function namedCollection(doc, of, name, read) {
  const lists = (rareDataOf(doc, true).namedCollections ??= new InternalMap());
  const key = of + ' ' + name;
  if (!lists.has(key)) lists.set(key, liveHTMLCollection(read));
  return lists.get(key);
}

// The document's supported property NAMES, in tree order, each once — the engine's (collections.rs `document_names`):
// none while no element has had a name one may be found by, and only the names the gate has, so none is listed that
// the getter would not find.
const NO_NAMES = objectFreeze(newList());
function docSupportedNames(doc) {
  if (!docNamedPropsSeen || isXMLDocumentObject(doc)) return NO_NAMES;
  return listFilter(dom.documentNames(nidOf(doc)), (name) => DOC_NAMED_PROPS[name] === true);
}

// DocumentFragment: a Node-shaped subtree root that's *not* in the
// document tree. Standard appendChild / removeChild / etc. inherit
// from Node. nodeType=11 per spec. Inserted into a parent, its children
// move there and the fragment is left empty (DOM "insert" step 3:
// `nodesOf`, `changeChildren`).

// Its members, and ParentNode / NonElementParentNode's (generated/bindings.js `made`).
const DocumentFragment = defineDocumentFragment(Node, {
  brand: (o) => nodeObjectTypeOf(o) === NODE_FRAGMENT,
  construct: (newTarget) => fragmentNode(newTarget, globalThis.document),
  getElementById(frag, id) { return findById(frag, id); },
  get_children: childrenOf,
  get_firstElementChild: firstElementChildOf,
  get_lastElementChild: lastElementChildOf,
  get_childElementCount: childElementCountOf,
  prepend: parentNodePrepend,
  append: parentNodeAppend,
  replaceChildren: parentNodeReplaceChildren,
  moveBefore: parentNodeMoveBefore,
  querySelector(frag, selectors) { return selectFirst(frag, selectors); },
  querySelectorAll: matchesFor
});

// ShadowRoot: a DocumentFragment that lives as a sibling tree off
// a host Element. Same query API (`querySelector` / `getElementById`)
// as Element; queries from outside the shadow tree don't descend in.
// CSSOM-View `elementFromPoint` on a document or a shadow root (`scope`): the topmost element at the viewport point, and
// `elementsFromPoint`: every element painted there, topmost first — the engine's (hit_test.rs `elementsFromPoint`).
const elementFromPointIn = (scope, x, y) => listFirst(elementsAtPoint(scope, x, y, false)) ?? null;
const elementsFromPointIn = (scope, x, y) => elementsAtPoint(scope, x, y, true);
// (…in the scope's own document, hit-tested by the realm whose document it is — another realm's member asked of a
// frame's answers the frame's — and none for a document that is not fully active: one with no browsing context, a
// `createHTMLDocument` one's, or a frame's its navigation or removal left behind — Chrome)
function elementsAtPoint(scope, x, y, all) {
  const doc = nodeTypeOf(scope) === NODE_DOC ? scope : nodeDocumentOf(scope);
  const realm = foreignRealmOf(doc);
  if (realm) return realm.elementsAtPoint(scope, x, y, all);
  if (!fullyActive(doc)) return pageList();
  ensureLayout(LAY_OUT_SHOWN);
  return dom.elementsFromPoint(scope, x, y, all);
}
NATIVE_REALM.elementsAtPoint = elementsAtPoint;
// …and `caretPositionFromPoint`: the caret position at the viewport point, the engine's (text_geometry.rs) — none for a
// document with no browsing context.
function caretPositionFromPointIn(doc, x, y, options) {
  const realm = foreignRealmOf(doc);
  if (realm) return realm.caretPositionFromPoint(doc, x, y, options);
  if (!fullyActive(doc)) return null;
  const at = caretPlaceAt(x, y, options.shadowRoots);
  return at === undefined ? null : new CaretPosition(PLATFORM, at[0], at[1]);
}
function caretPlaceAt(x, y, shadowRoots) {
  ensureLayout(LAY_OUT_SHOWN);
  return dom.caretPositionFromPoint(x, y, shadowRoots);
}
// (…a frame's document asked by another realm's member answers by the frame's)
NATIVE_REALM.caretPositionFromPoint = caretPositionFromPointIn;
// …and `caretRangeFromPoint`, which no spec has now: a collapsed Range there, out of every shadow tree (Chrome, Firefox) — a
// form field at its start, no offset in its value one of a Range's (Firefox; Chrome has the place before the field).
function caretRangeFromPointIn(doc, x, y) {
  const realm = foreignRealmOf(doc);
  if (realm) return realm.caretRangeFromPoint(doc, x, y);
  if (!fullyActive(doc)) return null;
  const at = caretPlaceAt(x, y, NO_ARGUMENTS);
  if (at === undefined) return null;
  const field = isHtml(at[0], 'input') || isHtml(at[0], 'textarea');
  const range = newRange(doc);
  setRangePoint(range, RANGE_BOTH, at[0], field ? 0 : at[1]);
  return range;
}
NATIVE_REALM.caretRangeFromPoint = caretRangeFromPointIn;
// CSSOM View's CaretPosition: a caret position — its node and its offset there — and the caret's rect.
const caretPositionOf = (o) => slotsOf(o, 'CaretPosition');
const CaretPosition = defineCaretPosition({
  init(slots, offsetNode, offset) {
    slots.offsetNode = offsetNode;
    slots.offset = offset;
  },
  // (…a new rect each time: zero wide, where the layout has the place — text_geometry.rs `caret_rect` — else none)
  getClientRect(p) {
    const { offsetNode, offset } = caretPositionOf(p);
    const r = caretRectOf(offsetNode, offset);
    return r ? new DOMRect(r[0], r[1], r[2], r[3]) : null;
  }
});

// `adoptedStyleSheets`, an ObservableArray<CSSStyleSheet> (Web IDL §3.10, generated: webidl.js `observableArray`), and
// its backing list — the engine's (`adoptedSheet*`, dom.rs `AdoptedSheets`), the one the cascade takes and the only one
// there is: a sheet set at an index (push / splice / an index written), checked as CSSOM's "set an indexed value" says,
// and the list cut (`length` written, the last index deleted), each moving the cascade as reassigning the whole
// attribute does.
const adoptedSheetSteps = {
  length: (root) => dom.adoptedSheetCount(root),
  valueAt: (root, index) => dom.adoptedSheetAt(root, index),
  set(root, index, sheet) {
    const { id, constructorDocument } = slotsOf(sheet, 'CSSStyleSheet');
    dom.adoptedSheetPut(root, index, sheet, id, constructorDocument === null ? null : nidOf(constructorDocument));
    engineWritten();
  },
  truncate(root, length) {
    dom.adoptedSheetsTruncate(root, length);
    engineWritten();
  }
};

// A shadow root's mode, the engine's closed flag (`SHADOW_CLOSED`, set as it is attached) — never its `mode` member,
// which a page may replace.
export const shadowRootMode = (sr) => (shadowIs(sr, SHADOW_CLOSED) ? 'closed' : 'open');
// (…a fragment, whose node document its host's: its attaching, which alone makes one, sets it)
function shadowRootNode() {
  const self = nodeObject(ShadowRoot, NODE_FRAGMENT);
  stampShadowRoot(self);
  registerNativeNode(self);
  return self;
}
// ShadowRoot's members (generated/bindings.js `classOnly`) — DocumentOrShadowRoot's among them, Document's alike where the
// two answer alike.
registerInterface('ShadowRoot', (o) => isShadowRoot(o) && isNodeObject(o));
const ShadowRoot = defineShadowRoot(DocumentFragment, {
  // (Chrome's `elementFromPoint` / `elementsFromPoint`, no spec's: the document's hit test, retargeted against this root
  // (`elementFromPointIn`) — so a hit inside a tree nested in this one answers as its host — and its `getSelection`: the
  // document's one selection, whose range may be in this tree)
  elementFromPoint: (root, x, y) => elementFromPointIn(root, x, y),
  elementsFromPoint: (root, x, y) => elementsFromPointIn(root, x, y),
  getSelection: (root) => realmHooks.getSelection(nodeDocumentOf(root)),
  get_mode: shadowRootMode,
  get_host: (root) => hostOf(root),
  get_delegatesFocus: (root) => shadowIs(root, SHADOW_DELEGATES_FOCUS),
  get_slotAssignment: (root) => (shadowIs(root, SHADOW_MANUAL_SLOTS) ? 'manual' : 'named'),
  get_clonable: (root) => shadowIs(root, SHADOW_CLONABLE),
  get_serializable: (root) => shadowIs(root, SHADOW_SERIALIZABLE),
  // (…set at attachShadow: unset, it tracks the node document, as an element's does; else the scoped or null registry
  // the tree was made with)
  get_customElementRegistry: shadowRootRegistry,
  get_styleSheets: styleSheetListOf,
  // (…a rule-set change the document cascade key can't see: the cascade version moves, which hands the tree's sheets
  // to the style engine again — sheet_feed.rs `feed_shadows` — and re-keys every rule-set-keyed memo)
  observe_adoptedStyleSheets: adoptedSheetSteps,
  // The focused element retargeted against this tree: one in it, or the host in it of the tree it is in; none for one
  // elsewhere — its node document's focus (a root another realm made, adopted here, reads its document's realm's).
  get_activeElement: activeElementOf,
  get_fullscreenElement: fullscreenElementOf,
  get_pictureInPictureElement: () => null,
  get_pointerLockElement: () => null,
  getAnimations: (root) => animationsForRoot(root),
  setHTML,
  appendHTML,
  prependHTML,
  setHTMLUnsafe(root, html, options) { unsafely(setHTML, 'ShadowRoot setHTMLUnsafe', root, html, options); },
  appendHTMLUnsafe(root, html, options) { unsafely(appendHTML, 'ShadowRoot appendHTMLUnsafe', root, html, options); },
  prependHTMLUnsafe(root, html, options) { unsafely(prependHTML, 'ShadowRoot prependHTMLUnsafe', root, html, options); },
  streamHTML,
  streamAppendHTML,
  streamPrependHTML,
  streamHTMLUnsafe(root, options) { return streamUnsafely(streamHTML, 'ShadowRoot streamHTMLUnsafe', root, options); },
  streamAppendHTMLUnsafe(root, options) { return streamUnsafely(streamAppendHTML, 'ShadowRoot streamAppendHTMLUnsafe', root, options); },
  streamPrependHTMLUnsafe(root, options) { return streamUnsafely(streamPrependHTML, 'ShadowRoot streamPrependHTMLUnsafe', root, options); },
  getHTML: getHTMLOf,
  get_innerHTML: innerHTMLOf,
  set_innerHTML(root, html) { setInnerHTML(root, trustedLegacyInput(root, html, 'ShadowRoot innerHTML')); },
  installEventHandlers: installEventHandlerAttrs
});

// ── ElementInternals, its CustomStateSet and ValidityState ───────────
// CustomStateSet (HTML §4.13.6.8), generated from its IDL: a setlike<DOMString> the platform makes for an
// ElementInternals, its states a Set in its slots. A mutation that changed it mirrors the set into the element's arena
// node, where the native matcher answers `:state()` — a cascade input no attribute and no DOM change stands behind, whose
// write moves the style-state generation (dom.rs `set_custom_states`). (Reads are free.)
const statesOf = (o) => slotsOf(o, 'CustomStateSet');
const CustomStateSet = defineCustomStateSet({
  init(slots, element) {
    slots.set = new InternalSet();
    slots.element = element;
  },
  setOf: (states) => statesOf(states).set,
  setChanged(states) {
    const s = statesOf(states);
    syncCustomStates(s.element, s.set);
  }
});

// ValidityState's flags, in its IDL order, and a validity with none set.
const VALIDITY_FLAG_NAMES = [
  'valueMissing', 'typeMismatch', 'patternMismatch', 'tooLong', 'tooShort', 'rangeUnderflow', 'rangeOverflow',
  'stepMismatch', 'badInput', 'customError'
];
const CUSTOM_ERROR = 1 << VALIDITY_FLAG_NAMES.indexOf('customError');
const NO_VALIDITY_FLAGS = Object.freeze(Object.fromEntries(listMap(VALIDITY_FLAG_NAMES, (k) => [k, false])));
// …told by value, not by being this realm's NO_VALIDITY_FLAGS: a frame's ValidityState getter may be handed flags of this
// realm, and the other way round.
const noValidityFlags = (flags) => !listSome(VALIDITY_FLAG_NAMES, (k) => flags[k]);
// The flags of a native validity (bit `i` the `i`th of VALIDITY_FLAG_NAMES), each set of them one frozen object —
// NO_VALIDITY_FLAGS for none.
const FLAGS_OBJECTS = new InternalMap([[0, NO_VALIDITY_FLAGS]]);
function validityFlagsObject(bits) {
  let o = FLAGS_OBJECTS.get(bits);
  if (!o) {
    o = objectFreeze(objectFromList(listMap(VALIDITY_FLAG_NAMES, (k, i) => [k, (bits & (1 << i)) !== 0])));
    FLAGS_OBJECTS.set(bits, o);
  }
  return o;
}
// ValidityState (HTML §4.10.20.3), generated from its IDL: a live view of a control's validity — its slots hold
// `flagsOf`, every read asking the flags as they are now.
const validityState = defineValidityState({
  init(s, flagsOf) { s.flagsOf = flagsOf; },
  ...Object.fromEntries(listMap(VALIDITY_FLAG_NAMES, (k) => [`get_${k}`, (s) => s.flagsOf()[k]])),
  get_valid: (s) => noValidityFlags(s.flagsOf())
});
const validityStateOf = (flagsOf) => validityState.create(flagsOf);

// ElementInternals (HTML §4.13.7), generated from its IDL: made for a custom element by its attachInternals(), its slots
// its target element and its states (the CustomStateSet, a live set the `:state()` pseudo-class reads through the
// engine) — the rest is the element's, the engine's: whether it is a form-associated custom element (its definition's),
// its validity and validation message, and its default ARIA semantics. The form-associated members throw
// NotSupportedError unless the element is one; `shadowRoot` exposes the element's shadow root where it is available to
// element internals, a closed one too.
const internalsOf = (o) => slotsOf(o, 'ElementInternals');
// (…the form-associated members' first step: a NotSupportedError for an element that is not one)
function formAssociatedSlots(internals, member) {
  const s = internalsOf(internals);
  if (!dom.ceFormAssociated(s.target)) {
    throw new DOMException(`Failed to execute '${member}' on 'ElementInternals': The target element is not a form-associated custom element.`, 'NotSupportedError');
  }
  return s;
}
// A value `setFormValue` was given, as the element keeps it: a FormData as its entries, anything else as it is.
const entriesOrValue = (value) => (isFormData(value) ? listSlice(formDataEntries(value)) : value);
// ARIAMixin on ElementInternals (HTML §2.6.1, an ElementInternals the reflected target): its content attributes are
// the target element's internal content attribute map's — the element's DEFAULT semantics, which its own role / aria-*
// attributes override (testdriver-vendor's get_computed_role/label read both sides in that order) — the engine's
// (element_references.rs), strings kept verbatim; its element references the engine's too, its explicitly set ones
// its own, a list's getter the same frozen array while the elements are the same.
const internalsAria = {};
const targetNid = (internals) => nidOf(internalsOf(internals).target);
const ariaAttributeOf = (idl) => (idl === 'role' ? 'role' : `aria-${asciiLower(stringSlice(idl, 4))}`);
for (const idl of ARIA_STRING_MEMBERS) {
  const attr = ariaAttributeOf(idl);
  internalsAria[`get_${idl}`] = (internals) => dom.internalAttribute(targetNid(internals), attr);
  internalsAria[`set_${idl}`] = (internals, v) => { dom.setInternalAttribute(targetNid(internals), attr, v); };
}
// (…the setter steps of a reference: null deletes the content attribute and forgets what was set, else it is "" and
// the engine holds `elements`)
function setInternalsReferences(internals, attr, elements) {
  const nid = targetNid(internals);
  dom.setInternalAttribute(nid, attr, elements === null ? null : '');
  dom.setReferencedElements(nid, attr, elements, true);
}
for (const idl of Object.keys(ARIA_ELEMENT_REF_ATTRS)) {
  const attr = ARIA_ELEMENT_REF_ATTRS[idl];
  internalsAria[`get_${idl}`] = (internals) => dom.referencedElements(targetNid(internals), attr, false, true);
  internalsAria[`set_${idl}`] = (internals, v) => setInternalsReferences(internals, attr, v === null ? null : [v]);
}
for (const idl of Object.keys(ARIA_ELEMENT_REFLIST_ATTRS)) {
  const attr = ARIA_ELEMENT_REFLIST_ATTRS[idl];
  internalsAria[`get_${idl}`] = (internals) => {
    const elements = dom.referencedElements(targetNid(internals), attr, true, true);
    return elements === undefined ? null : sameFrozenElements(internals, attr, elements);
  };
  internalsAria[`set_${idl}`] = (internals, v) => setInternalsReferences(internals, attr, v);
}
const ElementInternals = defineElementInternals({
  init(slots, target) {
    slots.target = target;
    slots.states = new CustomStateSet(PLATFORM, target);
  },
  // DocumentOrShadowRoot exposure: the (open OR closed) shadow root the element hosts — `Element.shadowRoot` hides a
  // closed root; this does not — where it is "available to element internals": declarative, or attached once the
  // element was custom (or being upgraded), not a closed one a script attached before.
  get_shadowRoot(internals) {
    const root = shadowRootOf(internalsOf(internals).target);
    return root && shadowIs(root, SHADOW_INTERNALS) ? root : null;
  },
  get_form: (internals) => formForControl(formAssociatedSlots(internals, 'form').target) || null,
  // Sets the target's submission value — what the form's entry list picks up for it (form-fields.js
  // `appendCustomElementEntries`) — and its state, what a history traversal back to its document hands its
  // formStateRestoreCallback (html-forms.js `restoreFormState`): `state` where given, else the value. A FormData is
  // stored as a SNAPSHOT of its entries, per spec: the element's value is "a list of entries", so a later mutation of
  // the caller's FormData must not reach the form.
  setFormValue(internals, value, state) {
    const rare = rareDataOf(formAssociatedSlots(internals, 'setFormValue').target, true);
    rare.submissionValue = entriesOrValue(value);
    rare.formState = state === undefined ? rare.submissionValue : entriesOrValue(state);
  },
  // HTML `setValidity(flags, message, anchor)`: the flags (a ValidityStateFlags dictionary) are the element's validity —
  // its custom validity (validity.rs `set_custom_validity`), as `:invalid` and its form read it; with any of them set,
  // `message` is required and non-empty; an `anchor` must be within the target's shadow-including subtree.
  setValidity(internals, flags, message, anchor) {
    const target = formAssociatedSlots(internals, 'setValidity').target;
    const bits = listReduce(VALIDITY_FLAG_NAMES, (b, k, i) => (flags[k] ? b | 1 << i : b), 0);
    if (bits !== 0 && !message) {
      throw new TypeError("Failed to execute 'setValidity' on 'ElementInternals': The second argument should not be empty if one or more flags in the first argument are true.");
    }
    // (…the flags and the message set before the anchor is checked: HTML's steps 5–8, then 10)
    setCustomValidityOf(target, bits, message ?? '');
    if (anchor !== undefined) {
      if (!dom.shadowIncludingInclusiveAncestor(target, anchor)) {
        throw new DOMException("Failed to execute 'setValidity' on 'ElementInternals': The validation anchor is not a shadow-including descendant of the element.", 'NotFoundError');
      }
    }
    // (…its validation anchor, where the problem is reported: none where none was given)
    rareDataOf(target, true).validationAnchor = anchor ?? null;
  },
  get_willValidate: (internals) => willValidateOf(formAssociatedSlots(internals, 'willValidate').target),
  get_validationMessage: (internals) => validationMessageOf(formAssociatedSlots(internals, 'validationMessage').target),
  get_validity: (internals) => validityOf(formAssociatedSlots(internals, 'validity').target),
  // (…its element's labels — a form-associated custom element is labelable — the same live list every time)
  get_labels: (internals) => labelsOf(formAssociatedSlots(internals, 'labels').target),
  checkValidity: (internals) => checkValidityOf(formAssociatedSlots(internals, 'checkValidity').target),
  reportValidity: (internals) => reportValidityOf(formAssociatedSlots(internals, 'reportValidity').target),
  // (…[SameObject]: its CustomStateSet, which the `:state(ident)` pseudo-class reads)
  ...internalsAria
});

// ── Slot assignment (DOM §"assigning slottables and slots") ─────────
// The engine assigns (slots.rs) where the tree and the attributes change (dom.rs `slot_steps`), and signals each slot
// whose assigned nodes changed, whose slotchange fires here; assignedSlot / assignedNodes / assignedElements read what
// it stored. `shadowHostCount` gates the bindings' own shadow work (the flattened event path, focus): it only rises — a
// host removed mid-page keeps it — but `visit()` rebuilds the VM per page, so a shadow-free page starts (and stays) at
// zero.
let shadowHostCount = 0;
// …mirrored to the global AT BOOT, not only when a host appears. Every read site is
// `realmHooks.shadowHostCount`, and a global that has never been assigned costs a property MISS
// on the global proxy — proxy, then the global object, then `Object.prototype`, then fail — where an
// existing one is a monomorphic load. Seventeen of those sites sit on the engine's hottest paths, and
// on a page with no shadow DOM at all (nearly every page) the miss was measured at ~19% of a 400-row
// relayout: 53.1 ms against 43.5 ms with this line. The value is the same `0` the reads already
// treated `undefined` as; only its EXISTENCE changed.
realmHooks.shadowHostCount = shadowHostCount;
// A shadow tree come to be hosted in this realm's arena — attached, or adopted with its host from another realm's,
// whose count it was in (`nodeIn`), whichever realm's code did it: counted, and the count mirrored to a global so the
// cascade (a separate module, can't import this without a cycle) can cheaply skip its shadow-scope work on shadow-free
// pages (rule 3).
NATIVE_REALM.shadowHosted = () => {
  shadowHostCount++;
  realmHooks.shadowHostCount = shadowHostCount;
};

// HTML's "insert a template start tag" with a shadowrootmode (§13.2.6.4.4), as the parser (html_parse.rs) asks: the
// declarative shadow root the template attaches to `host`, its children then parsed straight into it — or null where
// the host takes none (it hosts one already, or attachShadow throws), the template then inserted as any other.
export function attachDeclarativeShadow(host, template) {
  if (shadowRootOf(host)) return null;
  // (…the flags its attributes ask, the engine's — `shadowrootcustomelementregistry` its registry null, kept null as it
  // is adopted: custom_elements.rs `declarativeShadowFlags`)
  const asked = dom.declarativeShadowFlags(nidOf(template)), keepNull = (asked & DECLARATIVE_NULL_REGISTRY) !== 0;
  let sr;
  try {
    sr = attachShadowRoot(host, asked & ~DECLARATIVE_NULL_REGISTRY, keepNull ? null : undefined);
  } catch (_) {
    return null;
  }
  if (keepNull) dom.ceSetKeepNull(sr, true);
  // …and the sheets its `shadowrootadoptedstylesheets` names adopted, constructed here of what each is (adopted_sheets.rs
  // `declarativeSheets`).
  const named = dom.declarativeSheets(nidOf(sr), nidOf(template));
  if (named !== undefined && named.length !== 0) {
    const sheets = newList();
    for (let i = 0; i < named.length; i += 2) listPush(sheets, constructedSheetOf(named[i], named[i + 1]));
    replaceObservableArray(adoptedSheetSteps, sr, sheets);
  }
  return sr;
}

// …the engine's parse build attaching one as it goes (html_parse.rs `attach_shadow`).
hostSteps.attachParsedShadow = attachDeclarativeShadow;

// The slot `node` is assigned to, per "find a slot". `openOnly` mirrors the
// `assignedSlot` getter's open flag (a slot in a closed shadow tree is hidden).
function findSlotForSlottable(node, openOnly) {
  const parent = parentOrHostOf(node);
  if (!parent) return null;
  const sr = shadowRootOf(parent);
  if (!sr) return null;
  if (openOnly && shadowRootMode(sr) !== 'open') return null;
  return assignedSlotOf(node);
}
// The rendering update's "flush autofocus candidates" (focus_update.rs `flushAutofocus`).
realmHooks.flushAutofocus = () => dom.flushAutofocus();

// Move focus to the next (Tab) / previous (Shift-Tab) sequential focus stop — HTML's "sequential focus navigation", the
// engine's across navigables (focus_update.rs `sequentialFocus`), every realm's sheets of the agent fed first: the walk
// goes into frames' documents and out to the parent's, each read through its own realm's engine. Whether it moved the
// focus to an element. A cold path (Capybara's send_keys, testdriver), never on find / dispatch / dom_op.
hostSteps.advanceFocus = function (reverse) {
  const realms = dom.agentRealms();
  for (let i = 0; i < realms.length; i++) {
    const g = realms[i] === realmHooks.realmId() ? globalThis : realmGlobalOf(realms[i]);
    if (g) hooksOf(g)?.feedStyleEngineSheets?.();
  }
  return dom.sequentialFocus(!!reverse) === true;
};

// slot.assign(...nodes): the engine's (dom.rs `slot_assign`) — the slot's manually assigned nodes the ones given, each
// taken from the slot that had it, and the slots of every shadow root whose assignments moved assigned (`h.innerText`
// reads "M" after `s1.assign(m)`, as in Chrome).
export function assignManualSlottables(slot, nodes) {
  assignManual(slot, nodes);
  engineWritten();
}
const EMPTY_NODES = [];
export function slotAssignedNodes(slot, options) {
  return assignedNodesOf(slot, !!(options && options.flatten === true));
}

// Whether any shadow root is attached: the gate dispatch.js's flattened-tree event path is behind, so a shadow-free page
// keeps the cheap `parentOrHostOf`-only walk (rule 3).
export function hasShadowRoots() { return shadowHostCount > 0; }

setSlotChangeFirer(function fireSlotChange(slot) {
  // `slotchange` bubbles within the shadow tree, is not composed, and carries
  // no relatedTarget (a plain Event).
  fireEvent(slot, new Event('slotchange', { __proto__: null, bubbles: true }));
});

// HTMLBodyElement's and HTMLFrameSetElement's members no attribute reflects: WindowEventHandlers, which they reflect to
// their Window (`<body onpopstate>` → `window.onpopstate`; the engine's, event_handlers.rs). (GlobalEventHandlers' blur /
// error / focus / load / resize / scroll they forward too.)
export const windowReflectingElementMembers = { installEventHandlers: installEventHandlerAttrs };

// The inline-handler scope chain includes an element's form owner only when the element is form-associated
// (`isFormAssociated`): a plain element — or <label>/<legend>/<option>, which expose `.form` but aren't form-associated —
// contributes no form scope.
setScopeFormOwnerResolver((node) => (isFormAssociated(node) ? formForControl(node) || null : null));

// HTML "update the current document readiness", where the engine's update of it changed it (document_lifecycle.rs
// `docOpen`, `Lifecycle::the_end`, `docLoadNext`): a `readystatechange` at `doc`. (Turbo Drive's PageObserver dispatches
// `turbo:load` on the 'complete' one.)
export function readinessChanged(doc) {
  fireEvent(doc, new Event('readystatechange', { __proto__: null, bubbles: false, cancelable: false }));
}

// A document's DOMImplementation (DOM §4.5.1), generated from its IDL: `document.implementation`, one per document (the
// document's rare data), no page's to construct.
const implementationOf = (o) => slotsOf(o, 'DOMImplementation');
function xmlDocumentNode(ns, root, doctype) {
  const d = newXMLDocument();
  dom.xmlDocumentMade(nidOf(d), ns);
  if (doctype !== null) appendChild(d, doctype);
  if (root !== null) appendEdge(d, createElementIn(d, root.namespace, root.prefix, root.localName));
  return d;
}
function htmlDocumentNode(title) {
  const d = newHTMLDocument();
  dom.htmlDocumentMade(d, title);
  engineWritten();
  return d;
}
const DOMImplementation = defineDOMImplementation({
  init(slots, doc) {
    slots.doc = doc;
  },
  // (…a valid doctype name the only check: no namespace's)
  createDocumentType(impl, name, publicId, systemId) {
    if (!isValidDoctypeName(name)) {
      throw new DOMException(`The qualified name '${name}' is not a valid doctype name.`, 'InvalidCharacterError');
    }
    const doc = implementationOf(impl).doc;
    return madeBy(doc, 'doctypeNode', name, publicId, systemId, doc);
  },
  // (…an XMLDocument: its doctype — appended, as a node is: taken from wherever it was, its old parent's observers told —
  // then a root element of the validated qualified name where one is given — none for "", which a null one is; its
  // content type by its namespace)
  createDocument(impl, namespace, qualifiedName, doctype) {
    const ns = namespace === '' ? null : namespace;
    const root = qualifiedName === '' ? null : validateAndExtract(ns, qualifiedName, 'element');
    return madeBy(implementationOf(impl).doc, 'xmlDocumentNode', ns, root, doctype);
  },
  // (…an HTML document with no browsing context — URL about:blank, `location` null, as the constructor's — of a doctype
  // and an `html` holding a `head`, with a `title` where one is given, and a `body`)
  createHTMLDocument: (impl, title) => madeBy(implementationOf(impl).doc, 'htmlDocumentNode', title),
  // (…legacy: always true)
  hasFeature: () => true
});

// HTML "create an element for the token" with the will-execute-script flag
// (a LIVE, non-fragment parse): a token whose local name has a definition
// constructs the custom element SYNCHRONOUSLY, right there in the parser,
// BEFORE its attributes are set and its children appended — so the
// constructor sees an empty element, and the returned value (which need not
// be the one `super()` made) is what lands in the tree. A constructor that
// throws, skips `super()`, or returns a non-element / malformed element
// yields a FALLBACK element implementing HTMLUnknownElement (marked here;
// see the HTMLUnknownElement brand check), with the failure reported.
// (`def` the definition the engine found of it in the registry of `parent`, its
// intended parent, a node of `doc`: html_parse.rs `construct`. One of no
// definition is a plain element, which a later definition upgrades.)
// (…`cleanUp` what its construct callback is cleaned up after with, a microtask checkpoint, where one is due)
export function constructParsedCustomElement(def, parent, doc, prefix, cleanUp) {
  // (…a creation in a tree of a scoped registry, or an initialize()d document, PINS that association, like createElementIn's)
  const registry = ceRegistryOf(parent) ?? ceRegistryOf(doc);
  const el = createDefinedElement(def, doc, def.localName, registry, prefix, cleanUp);
  if (registry !== undefined) setCeRegistryOf(el, registry);
  return el;
}

// HTML "create an element" with a definition found and the synchronous custom elements flag set. A customized built-in
// is made the built-in element it extends, its is value set, "undefined", and upgraded at once — a throw reported and
// the element "failed", the same element, its prototype what the constructor left it (DOM "create an element" step
// 5.2): "precustomized" as its constructor runs, which Chrome and Firefox agree on (`:defined` false in it). An
// autonomous one is its constructor's own (`constructCustomElementSync`).
function createDefinedElement(def, doc, localName, registry, prefix = null, cleanUp = undefined) {
  if (def.localName === def.name) return constructCustomElementSync(def, doc, localName, registry, prefix, cleanUp);
  const el = createElementNode(localName, HTML_NS, localName, prefix);
  setIsValue(el, def.name);
  setNodeDocumentOf(el, doc);
  if (registry !== undefined) setCeRegistryOf(el, registry);
  if (!upgradeElement(el, def)) markFailed(el);
  cleanUp?.();
  return el;
}

// HTML "create an element" with the synchronous custom elements flag: run the
// constructor and validate what it returned. On ANY failure (a throw, a missing
// `super()`, a non-element / malformed return) the exception is REPORTED — never
// propagated to the caller — and the result is a plain element in custom element
// state "failed" (`markFailed`): it implements HTMLUnknownElement when its
// name is an autonomous custom element name, and it never upgrades later. Shared
// by `document.createElement` and the parser's create-an-element-for-the-token.
// `creationRegistry` is what the element being constructed should associate with
// (createElement's explicit `customElementRegistry` option, else the document's
// own association) — it is readable as `this.customElementRegistry` INSIDE the
// constructor, so it must be the caller's value, not re-derived here.
function constructCustomElementSync(def, doc, localName, creationRegistry, prefix, cleanUp) {
  // (…the agent's active custom element constructor map's entry for its constructor set as it runs: the engine's)
  dom.ceCreating(def.id, def, creationRegistry);
  try {
    let el;
    try { el = dom.constructWatched(def.ctor); } finally { cleanUp?.(); }
    dom.checkConstructed(nidOf(el), nidOf(doc), localName);
    // (…an HTML element of the local name it was looked up by, its prefix given once its constructor has returned,
    // which saw none — DOM "create an element" 5.1.3.9: its identity's, the object a script holds, and its arena node's)
    if (prefix !== null) {
      setPrefix(el, prefix);
      dom.setElementPrefix(el, prefix);
    }
    return el;
  } catch (e) {
    // (…what is no Error of the place the element is created at: Chrome and Firefox)
    try { realmHooks.reportCallbackError(def.ctor, e, true); } catch (_) {}
    // A failed element's interface is HTMLUnknownElement — not the HTMLElement an undefined custom element name is born
    // as.
    const fb = elementObject(NAMESPACE_TARGETS.htmlUnknown, localName, HTML_NS, localName, prefix);
    markFailed(fb);
    return fb;
  } finally {
    dom.ceCreated(def.id, def);
  }
}

// The ElementInternals attached to `el`, null for none (attachInternals keeps it in the element's rare data) — what the
// WPT harness's accessibility queries read too (testdriver-vendor.js).
const internalsAttached = (el) => rareDataOf(el)?.internals ?? null;
hostSteps.internalsOf = internalsAttached;

// A document's HOVER (`:hover`), `el` or none — the engine's, a frame's container hovered in its parent's with it
// (pointer.rs `set_hovered`): by the driver and by specs alike.
export function setHoveredElement(doc, el) {
  dom.setHovered(nidOf(doc), el ? nidOf(el) : null);
}
NATIVE_REALM.focusLost = loseFocus;
NATIVE_REALM.focusGained = gainFocus;
NATIVE_REALM.selectText = selectText;
NATIVE_REALM.focusIn = focusIn;
NATIVE_REALM.adoptNode = adoptNode;

// The stream hooks a script-created parser the engine made streaming runs under — a page's document's, its scripts run
// as a page load's: its realm's (bridge.entry.js `realmHooks.documentParser`), whichever realm's code writes into it.
function streamingParserOf(doc) {
  return (doc === globalThis.document ? realmHooks : hooksOf(realmGlobalOf(hostNamespace.contextOf(doc)))).documentParser;
}
// What the steps of dynamic markup insertion do first (document_lifecycle.rs `markup_steps`, `docMarkupSteps`), what stops
// them thrown: return; go on — open the document, write at the end of its script-created parser's input, end that input;
// write at the insertion point of the script its active parser runs; open it first, and then write — whether its
// script-created parser streams, and which parse its active parser is (`MARKUP_PARSER_SHIFT` up).
// (…its step the bits below `MARKUP_STREAMING`)
const MARKUP_STEP = MARKUP_STREAMING - 1;
function markupSteps(doc, op, steps) {
  const answer = dom.docMarkupSteps(nidOf(doc), steps, steps === MARKUP_STEPS_OPEN ? dom.entryRealm() : -1);
  const step = answer & MARKUP_STEP;
  if (step < MARKUP_THROW_XML) return answer;
  if (step === MARKUP_THROW_ORIGIN) throw new DOMException("Failed to execute 'open' on 'Document': Can only call open() on same-origin documents.", 'SecurityError');
  throw new DOMException(step === MARKUP_THROW_XML
    ? `Failed to execute '${op}' on 'Document': Only HTML documents support ${op}().`
    : `Failed to execute '${op}' on 'Document': Custom Element constructor should not use open(), close() or write().`, 'InvalidStateError');
}
// HTML "document open steps": the document emptied for rewriting — every child removed (its doctype too: "replace all
// with null") — and then made one to write (`docOpen`: its URL the entry document's, in no-quirks mode, loading, with a
// script-created parser of its own, which the writes feed until `close()`). None from a script its own parser is running
// (an active parser with a script nesting level above zero: Chrome and Firefox write on at the insertion point); an
// open parser of an earlier `open()` is abandoned for the new one. What `docOpen` answered, 0 where it did not open.
function openDocument(doc) {
  if ((markupSteps(doc, 'open', MARKUP_STEPS_OPEN) & MARKUP_STEP) !== MARKUP_GO) return 0;
  // (…the navigation its navigable has under way stopped, its document aborted with it: HTML "document open steps",
  // "stop loading" a navigable whose ongoing navigation is a navigation ID — what the document is written with is its
  // document from then on)
  if (doc === globalThis.document) realmHooks.stopLoading(true);
  // (…its listeners and handlers erased — those of its nodes that have any, shadow trees' included, the engine's to
  // find (`listenedIn`), and its window's where it is the window's document — then its old content removed as any is:
  // recorded, disconnected, a focused or hovered element in it neither any more)
  for (let i = 0, list = dom.listenedIn(nidOf(doc)); i < list.length; i++) {
    const node = list[i];
    if (node) eraseListenersAndHandlers(node);
  }
  const win = defaultViewOf(doc);
  if (win !== null && win.document === doc) eraseListenersAndHandlers(win);
  changeChildren(doc, ALL_CHILDREN, NO_NODES, null);
  const opened = dom.docOpen(nidOf(doc), dom.entryRealm());
  if (opened & OPENED_URL_MOVED) engineWritten();
  // (…what the page's parse had queued for its connection none of the written document's)
  if (opened & OPENED_STREAMING) streamingParserOf(doc).open();
  if (opened & OPENED_READY_CHANGED) readinessChanged(doc);
  // (…its container's document's load, held for what the document it was had been written, asked about again)
  if (opened & OPENED_LOAD_RELEASED) streamingParserOf(doc).loadReleased();
  return opened;
}
// A cookie-averse document (HTML): one with no browsing context — made with none, or one its navigable's active document
// no more, the engine's (navigables.rs `documentFullyActive`).
const cookieAverse = (doc) => hasNoBrowsingContext(doc) || !dom.documentFullyActive(nidOf(doc));
// HTML `document.cookie`'s next check: a document of an opaque origin has no cookies to read or write.
function cookieAllowed(verb) {
  const why = opaqueOriginRefusal({});
  if (why) throw new DOMException(`Failed to ${verb} the 'cookie' property ${verb === 'read' ? 'from' : 'on'} 'Document': ${why}`, 'SecurityError');
}
function documentNode(newTarget) {
  const self = nodeObject(newTarget, NODE_DOC);
  // (…its state the engine's, document-state.js, and what the bindings keep for it its rare data, as any node's is)
  defineDocumentUnforgeables(self);
  registerNativeNode(self);
  dom.documentMade(nidOf(self), newTarget === HTMLDocument ? HTML_DOCUMENT_BRAND : newTarget === XMLDocument ? XML_DOCUMENT_BRAND : 0);
  // (…a legacy platform object of its named properties, the Proxy every caller holds — the node's handle too)
  const proxy = documentObject(self);
  stampNodeProxy(proxy, self);
  if (dom) dom.setNodeObject(proxy);
  return proxy;
}
const documentObject = legacyDocument({
  namedGetter: documentNamedLookup,
  supportedNames: docSupportedNames
});
// (…its `get` withheld while no element of the realm has had a name it finds — `docNamedPropsSeen`, the realm's for
// good once set — when it would answer every read as the ordinary [[Get]] does: a document's reads cost what an
// object's with no named properties do on a page that names none)
const readDocumentNames = withheldTrap(documentObject, 'get');
// The element a legacy factory function (`new Option(…)`, `new Image(…)`, `new Audio(…)`) makes: an HTML one, of the
// current global object's associated Document.
export const createFactoryElement = (localName) => createElementIn(globalThis.document, HTML_NS, null, localName, undefined, null);
// Shared "create an element" step for createElement / createElementNS: build
// the element (custom-element upgrade only in the HTML namespace) and stamp
// its namespace slots + owner document.
export function createElementIn(doc, ns, prefix, localName, registry, isValue) {
  const realm = makingRealmOf(doc);
  if (realm !== null) return inRealm(realm, 'createElementIn', doc, ns, prefix, localName, registry, isValue);
  let el;
  // "Look up a custom element definition" (HTML) returns null for a document with
  // no browsing context, so createElement in an INERT document — a createHTMLDocument
  // / createDocument result, a cloned or DOMParser document — builds a plain
  // (undefined-state) element rather than constructing the custom element. It
  // upgrades later when connected into / adopted by a browsing-context document.
  // Only this realm's live `document` has a browsing context.
  //
  // `registry` is the element's custom element registry (createElement's
  // customElementRegistry option, or a scoped shadow tree's registry): a
  // CustomElementRegistry to associate + look up in, `null` for the explicit
  // null-registry state, or `undefined` for the document's default (the global
  // registry in the live document, null in an inert one). The default path stays
  // exactly as before — no registry set, definitions from the global registry.
  // `isValue` (from createElement's `is` option) selects a customized built-in
  // definition when present.
  const explicit = registry !== undefined;
  // Default (unset) → the document's global registry; an explicit scoped registry →
  // its own definitions; explicit null → no definition. The lookup matches an
  // autonomous CE by local name or a customized built-in by (local name + is value).
  // Use the MODULE's registry binding, not `globalThis.customElements` — a page may
  // delete / overwrite the `window.customElements` property, yet its defined elements
  // must still construct (overwritten-customElements-global).
  // The document's ACTIVE registry (global in the live document, null in an
  // inert one, its scoped association after initialize()) unless overridden.
  const lookupReg = ns !== HTML_NS ? null : explicit ? registry : documentRegistry(doc);
  // …by the local name as it is: `createElement` has already ASCII-lowercased it, and `createElementNS` keeps its
  // case (`x-Ö` is defined, and looked up, as `x-Ö`).
  const def = lookupReg ? lookupCEDefinition(lookupReg, localName, isValue) : undefined;
  if (def) {
    // HTML "create an element" with the synchronous flag set — the shared
    // construct-and-validate (see constructCustomElementSync): a constructor
    // that throws or returns a malformed element REPORTS (never propagates to
    // the createElement caller) and yields a "failed" element with this local
    // name — a real `<div>` for a customized built-in, an
    // HTMLUnknownElement-implementing element for an autonomous name.
    el = createDefinedElement(def, doc, localName, explicit ? registry : ceRegistryOf(doc), prefix);
  } else {
    el = createElementNode(localName, ns, localName, prefix);
  }
  // The is value is an internal slot (NOT an `is` content attribute): it keeps a
  // customized built-in matchable after creation and drives `:defined`.
  if (isValue != null) setIsValue(el, String(isValue));
  setNodeDocumentOf(el, doc);
  // Record only a non-default (scoped or explicit-null) association; the default
  // leaves its registry unset so registryForElement resolves to the global registry.
  if (explicit) setCeRegistryOf(el, registry);
  // A creation in an initialize()d document PINS the scoped association on the
  // element (adoption must not strip it); the common live/inert default stays
  // unstamped (no read of it before a document has one — rule 3).
  else if (ceInitializedOf(doc) === true && ns === HTML_NS) setCeRegistryOf(el, ceRegistryOf(doc));
  return el;
}
// HTML "document write steps": `html` into the input stream at the insertion point — the page's own parser's, from a
// script it is running, or the script-created parser's that `open()` made, which parses it up to there (running the
// scripts it closes) before `write` returns. With no insertion point at all, the document is opened first — a page
// that has loaded is wiped, as in a browser — unless its ignore-destructive-writes counter is up (an external script
// it fetched is running: an `async` one's `write` is ignored) or it is being unloaded.
function documentWrite(doc, html) {
  const answer = markupSteps(doc, 'write', MARKUP_STEPS_WRITE);
  let streaming = (answer & MARKUP_STREAMING) !== 0, parser = answer >>> MARKUP_PARSER_SHIFT;
  switch (answer & MARKUP_STEP) {
    case MARKUP_RETURN: return;
    case MARKUP_AT_SCRIPT: writeAtScript(doc, html); return;
    case MARKUP_OPEN_FIRST: {
      // (…none where it did not open after all)
      const opened = openDocument(doc);
      if (!opened) return;
      streaming = (opened & OPENED_STREAMING) !== 0;
      parser = opened >>> OPENED_PARSER_SHIFT;
    }
  }
  if (streaming) streamingParserOf(doc).write(doc, parser, html);
  else if (writeScriptCreated(doc, parser, html, null)) setReadyState(doc, 'complete');
}
function documentOpen(doc) {
  openDocument(doc);
  return doc;
}
// HTML "document close steps": the script-created parser's input stream ended — the document parsed to its end, and
// "the end" run for it where it has a browsing context (the realm's: `realmHooks.documentParser`); else it is complete.
function documentClose(doc) {
  const answer = markupSteps(doc, 'close', MARKUP_STEPS_CLOSE);
  if ((answer & MARKUP_STEP) !== MARKUP_GO) return;
  const parser = answer >>> MARKUP_PARSER_SHIFT;
  if (answer & MARKUP_STREAMING) streamingParserOf(doc).close(doc, parser);
  else if (closeScriptCreated(doc, parser, null)) setReadyState(doc, 'complete');
}
// DOM "flatten element creation options" of `member`'s `options` — a string, a legacy form which says nothing, or an
// ElementCreationOptions: the name of the customized built-in element to make (null: none) and the registry to look its
// definition up in (undefined: the document's), of which a page gives one.
const NO_CREATION_OPTIONS = { is: null, registry: undefined };
function elementCreationOptions(doc, options, member) {
  if (typeof options !== 'object') return NO_CREATION_OPTIONS;
  const { is = null, customElementRegistry } = options;
  if (customElementRegistry === undefined) return is === null ? NO_CREATION_OPTIONS : { is, registry: undefined };
  if (is !== null) {
    throw new DOMException(`Failed to execute '${member}' on 'Document': 'is' and 'customElementRegistry' cannot both be given.`, 'NotSupportedError');
  }
  return { is, registry: askedRegistry(doc, customElementRegistry, 'Document', member) };
}
// `Document.importNode(node, options)` — a clone of `node` whose node document is
// THIS document. Turbo Drive's `importStreamElements` does
// `document.importNode(streamElement, true)` to graft turbo-stream fragments
// (parsed in an inert DOMParser document) into the live tree.
function importNode(doc, node, options) {
  // (…a document or a shadow root is no node to import)
  if (nodeTypeOf(node) === NODE_DOC || isShadowRoot(node)) {
    throw new DOMException(`Failed to execute 'importNode' on 'Document': The node provided is a ${isShadowRoot(node) ? 'shadow root' : 'document'}, which may not be imported.`, 'NotSupportedError');
  }
  const realm = makingRealmOf(doc);
  if (realm !== null) return inRealm(realm, 'importNode', doc, node, options);
  // `(boolean or ImportNodeOptions)`, converted: the legacy boolean says whether to clone deep (absent, false); an
  // ImportNodeOptions — null's too — clones deep unless `selfOnly`, and its `customElementRegistry`, where it gives
  // one, is the fallback registry ("use the importing document's" where it does not).
  const deep = typeof options === 'boolean' ? options : !options.selfOnly;
  const registry = (typeof options === 'boolean' ? undefined : askedRegistry(doc, options.customElementRegistry, 'Document', 'importNode')) ?? ceRegistryOf(doc);
  if (nodeTypeOf(node) === NODE_ATTRIBUTE) {
    const copy = cloneNode(node, false);
    setNodeDocumentOf(copy, doc);
    return copy;
  }
  const made = engineClone(node, deep, true), out = made[0];
  // Each node of the clone given this document, and the registry it has there (adopt.rs `importInto`); the bindings
  // register the names of its elements, which this realm's named properties are to know (a clone another realm's code
  // made registered them there) — the clone this realm's, as its node document is, before its names are: an adoption's.
  const imported = dom.importInto(nidOf(out), doc, registryCodeOf(registry), registry);
  adoptIntoThisRealm(out);
  for (let i = 0; i < imported.length; i++) registerNamesOf(imported[i]);
  // (…and its images, whose data are updated in this document, not the source's: a copy for one that is not fully active
  // has none, though the source shows its own — Chrome 159 and Firefox 162, 2026-12-28)
  if (doc === globalThis.document) updateImagesIn(out, IMAGE_MADE);
  // Elements inert in `<template>.content` / a DOMParser doc aren't upgraded at creation; the copies are upgraded now,
  // in this document, in the order the clone made them — each against ITS registry, shadow trees included.
  upgradeCopies(made, 1);
  return out;
}
function adoptNode(doc, node) {
  // DOM §4.5: adopting a document is not supported.
  if (nodeTypeOf(node) === NODE_DOC) {
    throw new DOMException("Failed to execute 'adoptNode' on 'Document': The node provided is of type '#document', which may not be adopted.", 'NotSupportedError');
  }
  // A shadow root cannot be adopted (it is owned by its host's tree).
  if (isShadowRoot(node)) {
    throw new DOMException("Failed to execute 'adoptNode' on 'Document': The node provided is a shadow root, which may not be adopted.", 'HierarchyRequestError');
  }
  // (…by the realm whose document it is — a frame's, its parent's code inserting into it — whose images and named
  // properties the adoption updates)
  const realm = foreignRealmOf(doc);
  if (realm !== null) return realm.adoptNode(doc, node);
  const from = parentNodeOf(node);
  if (from) {
    try { removeChild(from, node); } catch (_) {}
  }
  // (…an attribute, no tree's: taken from its element first, as a node from its parent, its node document its own)
  if (nodeTypeOf(node) === NODE_ATTRIBUTE) {
    if (attrOwnerOf(node)) removeAttrKey(attrOwnerOf(node), attrStoreKeyOf(node));
    setNodeDocumentOf(node, doc);
    return node;
  }
  // DOM "adopt", the engine's (adopt.rs): its tree's node documents, custom element registries and adopted stylesheets,
  // its custom elements' adoptedCallbacks, its templates' contents. What the bindings have to do besides is for the
  // nodes it hands back: their names, which this realm's named properties are to know (an element a frame's script named).
  const steps = dom.adoptInto(node, doc);
  // (…and this realm's from here, as its node document is: a name it is given before any tree takes it this realm's)
  adoptIntoThisRealm(node);
  if (steps === undefined) return node;
  for (let i = 1; i < steps.length; i++) {
    registerNamesOf(steps[i]);
  }
  engineWritten();
  // (…and the images it brings into a fully active document, whose image data are updated there: HTML's relevant
  // mutations include an adoption — template contents' clone, inserted)
  if (doc === globalThis.document) updateImagesIn(node);
  if (steps[0]) queueBackupReactions();
  return node;
}
// `document.execCommand(command, showUI, value)` — deprecated but still in real browsers (Discourse's d-editor inserts
// its upload placeholders with `insertText`): the commands editing_commands.rs `COMMANDS` lists, each carried out in
// the focused text control or the editing host the selection is in — false for any other, where it has nothing to act
// on, and from a listener of one running — and for a document not fully active (one with no browsing context, or a
// navigated frame's), which Chrome and Firefox answer false, no clipboard event fired (measured; the editing draft
// says nothing of it).
const execCommand = (doc, command, value) => dom.documentFullyActive(nidOf(doc)) && carryOutCommand(doc, command, value, BY_SCRIPT);
// …and one the user's keys ask (keys.rs `KeyGesture`): a clipboard action's — Ctrl/Cmd + X, C or V, the default of its
// keydown — or a formatting command's (Control + B's `bold`), carried out as a user's gesture is: its `beforeinput`,
// which a listener cancels, its edit, its `input`.
export const keyboardCommand = (command, doc = globalThis.document) => carryOutCommand(doc, command, null, BY_USER);

// A command carried out as the engine sequences it (editing_commands.rs `Command`): each step taken here as it says —
// an event made and fired, the selection written to the clipboard, an editing host's edit finished — and what it asks
// answered, with the document's focused element and selection as they are then. Whether the command did. (…a drag's commands are
// for `editor` alone, a drop's of what `dropped` holds: `insertDropped`)
function carryOutCommand(doc, command, value, who, editor = null, dropped = null) {
  const inserted = () => dropped === null ? readOnlyPasteTransfer() : heldCopy(dropped);
  const next = (answer, store) => {
    const active = focusedElementOf(doc);
    return dom.commandNext(answer, store, active ? nidOf(active) : -1, realmHooks.selectionState(doc), defaultViewOf(doc) !== null);
  };
  const active = focusedElementOf(doc);
  let step = dom.commandGesture(
    nidOf(doc), command, value, who, realmHooks.clipboardPartition(), active ? nidOf(active) : -1, realmHooks.selectionState(doc),
    defaultViewOf(doc) !== null, editor === null ? -1 : nidOf(editor), dropped === null ? undefined : dataTransferStore(dropped)
  );
  try {
    while (typeof step === 'object') {
      switch (step[0]) {
        // A clipboard action's ClipboardEvent (Clipboard API §8), its clipboard data gone once dispatched (Chrome's; a
        // read that waited finds nothing) — what a canceled one's page left in it the engine's to write.
        case CLIPBOARD_EVENT: {
          const clipboardData = clipboardEventData(step[1]);
          let canceled = false;
          if (step[2] !== null) {
            try {
              const ev = new ClipboardEvent(step[1], { __proto__: null, bubbles: true, cancelable: true, composed: true, clipboardData });
              fireEvent(step[2], ev);
              canceled = eventState(ev).canceled;
            } catch (_) {}
          }
          step = next(canceled, dataTransferStore(clipboardData));
          setDataTransferMode(clipboardData, null);
          break;
        }
        case WRITE_SELECTION:
          writeSelectionToClipboard(doc);
          step = next();
          break;
        case SELECT_ALL:
          selectEverything(doc, step[1]);
          step = next();
          break;
        case BEFORE_INPUT: {
          const transfer = step[4] & TRANSFER ? inserted() : null;
          const ranges = step[4] & RANGES ? hostSteps.targetRangesFromSelection() : pageList();
          step = next(!fireBeforeInput(step[1], step[2], step[3], transfer, ranges));
          break;
        }
        // A text form control's edit, the engine's: what it changed finished, `input` fired where it says, with what.
        case EDITED:
          valueEdited(step[1], step[2]);
          controlEdited(step[1], step[2]);
          if (step[3]) fireInput(step[1], step[5], step[4], null);
          step = next();
          break;
        case HOST_EDIT:
          step = next(hostCommand(doc, step[1], step[2], step[3], step[4], step[5] & TRANSFER ? inserted() : null));
          break;
        case HOST_HISTORY:
          step = next(hostHistory(doc, step[1], step[2], step[3]));
          break;
        case HOST_FRAGMENT:
          step = next(hostFragment(doc, step[1], step[2], step[3], step[4], step[5] & TRANSFER ? inserted() : null));
          break;
        // (…the text of markup — a text control's or a `plaintext-only` host's `insertHTML` — the engine's, of its
        // fragment parsed where nothing of it runs)
        case MARKUP_TEXT:
          step = next(nidOf(inertFragment(step[1])));
          break;
      }
    }
    return step;
  } catch (e) {
    dom.commandAbort();
    throw e;
  }
}
// The default action of a `drop` in what the user edits (pointer.rs `DropPlace`), as Chrome and Firefox have it: what was
// selected, or the image `image`, deleted out of the editor `from` it was dragged out of (none where it is copied), and what
// `dropped` holds inserted in `editor` at (`node`, `offset`) as that has moved with the deletion, which takes the focus.
export function insertDropped(editor, node, offset, from, image, dropped) {
  const doc = nodeDocumentOf(editor);
  const control = isHtml(editor, 'input') || isHtml(editor, 'textarea');
  let place = null;
  if (!control) {
    place = newRange(doc);
    setRangePoint(place, RANGE_BOTH, node, offset);
  }
  if (from !== null) {
    if (image !== null) {
      const parent = parentNodeOf(image), index = childIndexOf(parent, image);
      realmHooks.select(parent, index, parent, index + 1, doc);
    }
    const held = control && from === editor ? dom.textSelection(nidOf(editor)) : null;
    carryOutCommand(doc, 'deletebydrag', null, BY_USER, from);
    if (held !== null && offset >= held[1]) {
      const left = dom.textSelection(nidOf(editor));
      if (left[0] === left[1]) offset -= held[1] - held[0];
    }
  }
  focusElement(editor);
  if (control) {
    if (dom.setTextSelection(nidOf(editor), offset, offset, 'none')) textSelectionChanged(editor, false);
  } else {
    const at = rangeStart(place);
    realmHooks.collapseSelection(at[0], at[1], doc);
  }
  carryOutCommand(doc, 'insertfromdrop', null, BY_USER, editor, dropped);
}
// The InputEvents an edit fires — not composed away, whatever it is at: `beforeinput` first where the plan says, whether no
// listener canceled it; `input` after. `data` and `dataTransfer` as the plan and the edit say.
function fireBeforeInput(target, inputType, data, dataTransfer, targetRanges) {
  try {
    const ev = new InputEvent('beforeinput', { __proto__: null, bubbles: true, cancelable: true, composed: true, data, inputType, dataTransfer, targetRanges });
    fireEvent(target, ev);
    return !eventState(ev).canceled;
  } catch (_) { return true; }
}
function fireInput(target, inputType, data, dataTransfer) {
  try {
    fireEvent(target, new InputEvent('input', { __proto__: null, bubbles: true, cancelable: false, composed: true, data, inputType, dataTransfer }));
  } catch (_) {}
}
// (…the sheets of a document's realm given to its style engine, which a command reads the styles of)
const feedSheetsOf = (doc) => (hooksOf(defaultViewOf(doc)) ?? realmHooks).feedStyleEngineSheets();
// An editing host's command: the engine's edit of it over the selection (editing_commands.rs `editCommand`), which says
// what the rest is — what it changed and wrote finished, the cloning steps of what it copied run, the selection put where
// it says, and `input` fired, with its `data`, where it says it fires.
function hostCommand(doc, host, name, value, inputType, dataTransfer) {
  const ends = selectionEnds(doc);
  if (!ends) return false;
  feedSheetsOf(doc);
  const made = dom.editCommand(nidOf(host), ends[0], ends[1], ends[2], ends[3], name, value, nidOf(doc), CHANGE_STEPS);
  if (made === undefined) return false;
  finishHostEdit(doc, made);
  if (made[0]) fireInput(host, inputType, made[1], dataTransfer);
  return true;
}
// …`undo`'s and `redo`'s: a step of the document's history (edit_history.rs `editHistory`), whatever is selected.
function hostHistory(doc, host, redo, inputType) {
  const made = dom.editHistory(nidOf(doc), redo, CHANGE_STEPS);
  if (made === undefined) return false;
  finishHostEdit(doc, made);
  fireInput(host, inputType, null, null);
  return true;
}
// …markup's: the selection deleted, the fragment made in the place that left — a script's by the Editing draft's own
// `createContextualFragment`, its scripts staying "already started": they do not run (Chrome, Firefox; the draft's own note
// on that step has it that its consequences "might be undesirable", and says none of running them), an image's handler
// does; a paste's in a document of its own, so nothing of it loads or runs, what it should not bring taken out by the
// engine's word — and its children put at the caret, `input` fired where anything changed.
function hostFragment(doc, host, markup, pasted, inputType, dataTransfer) {
  const ends = selectionEnds(doc);
  if (!ends) return false;
  const deleted = dom.editCommand(nidOf(host), ends[0], ends[1], ends[2], ends[3], 'insertHTML', '', nidOf(doc), CHANGE_STEPS);
  if (deleted !== undefined) finishHostEdit(doc, deleted);
  let fire = deleted !== undefined && deleted[0];
  const range = realmHooks.selectionRange(doc);
  if (range && markup !== '') {
    const fragment = pasted ? pastedFragment(markup, doc) : createContextualFragment(range, plainInput(markup));
    const at = selectionEnds(doc);
    feedSheetsOf(doc);
    const made = at && dom.editInsertFragment(nidOf(host), at[0], at[1], at[2], at[3], nidOf(fragment), CHANGE_STEPS);
    if (made) {
      finishHostEdit(doc, made);
      fire = true;
    }
  }
  if (fire) fireInput(host, inputType, null, dataTransfer);
  return true;
}
function inertFragment(markup) {
  const inert = newHTMLDocument();
  setContentType(inert, 'text/html');
  return createContextualFragment(newRange(inert), plainInput(markup));
}
function pastedFragment(markup, doc) {
  const fragment = inertFragment(markup);
  const removals = dom.pasteRemovals(nidOf(fragment));
  for (let i = 0, list = removals[0]; i < list.length; i++) {
    const node = list[i];
    removeChild(parentNodeOf(node), node);
  }
  for (let i = 1; i < removals.length; i += 2) removeAttribute(removals[i], removals[i + 1]);
  adoptNode(doc, fragment);
  return fragment;
}
// …what a command's edit answers finished: its changes, the cloning steps of what it copied, the attributes it wrote, and
// the selection where it says.
function finishHostEdit(doc, made) {
  const caret = made[2];
  const around = caret === CARET_AROUND || caret === CARET_BACKWARD;
  const written = 3 + (around ? 4 : caret === CARET_KEEP ? 0 : 2);
  const writtenEnd = written + 1 + 2 * made[written];
  const copiesEnd = writtenEnd + 1 + 3 * made[writtenEnd];
  for (let k = writtenEnd + 1; k < copiesEnd; k += 3) bindingsCloningSteps(made[k], made[k + 1], made[k + 2]);
  finishChanges(made, copiesEnd);
  for (let k = written + 1; k < writtenEnd; k += 2) attributeChanged(made[k], made[k + 1]);
  throwCloneException();
  if (around) realmHooks.select(made[3], made[4], made[5], made[6], doc, caret === CARET_BACKWARD);
  else if (caret !== CARET_KEEP) realmHooks.collapseSelection(made[3], made[4], doc);
  // (…a selectionchange however the caret came there: the engine's edit moved the selection's range with it already)
  if (caret === CARET_MOVED) realmHooks.scheduleSelectionChange(doc);
}
// A document's origin's effective domain (HTML §7.5.2), the engine's (realm_location.rs `effective_domain`): the domain a
// `document.domain` write set on it, else its host — the window's realm's origin, the creator's where it has none; null
// for an opaque origin.
const effectiveDomain = (doc) => dom.effectiveDomain(realmOfDocument(doc));
// …the realm whose origin a document has: its window's, the creator's for one with none.
const realmOfDocument = (doc) => realmOfGlobal(defaultViewOf(doc) ?? globalThis);
// The legacy presentational colours (HTML §16.3.4): the body element's attributes, reflected ([LegacyNullToEmptyString])
// where it is a `body` — the empty string, and a write doing nothing, where it is a `frameset`.
function bodyColorOf(doc, attr) {
  const b = bodyElementOf(doc);
  return b && attrsOf(b)[attr] != null ? String(attrsOf(b)[attr]) : '';
}
function setBodyColor(doc, attr, value) {
  const b = bodyElementOf(doc);
  if (b) setAttribute(b, attr, value);
}
// (…the body element, where it is a `body`: `bodyOf` answers an HTML one, a `frameset` too)
function bodyElementOf(doc) {
  const b = bodyOf(doc);
  return b && localNameOf(b) === 'body' ? b : null;
}
// A live collection of the document's, one per document (`document.embeds === document.embeds`), kept in its rare data:
// its HTML elements a filter takes (collections.rs) — an element of another namespace that shares a local name is none
// of them.
const documentCollection = (key, kind) => sameObject(key, (doc) => liveHTMLCollection(() => collectBy(doc, kind)));
const get_embeds = documentCollection('embeds', BY_EMBEDS);

// HTMLAllCollection (HTML §2.6.2), its members generated from its IDL: `document.all`, the document's elements in tree
// order — one per document, an object the engine makes HTML's [[IsHTMLDDA]] one and callable, its indices and names its
// interceptors' (legacy.rs `allCollectionObject`), so that `typeof document.all` is "undefined" and it is falsy.
const allOf = (o) => slotsOf(o, 'HTMLAllCollection');
// …its elements, as the tree is now (one list for as long as its edges are)
function allElements(doc) {
  const gen = currentEdgeGen(), rare = rareDataOf(doc, true);
  if (rare.allGen !== gen) {
    rare.allGen = gen;
    rare.allElements = collectByTagName(doc, '*', true);
  }
  return rare.allElements;
}
// …HTML's "all-named elements" of `name`: one of that id, and an `a`, `button`, `embed`, … of that name — the engine's
// (collections.rs `all_named`)
const allNamed = (doc, name) => dom.allNamed(nidOf(doc), name);
// …"get the all-named element(s)": none null, one that one, more a live HTMLCollection of them
function allNamedItem(doc, name) {
  const found = allNamed(doc, name);
  if (found.length < 2) return found[0] ?? null;
  return namedCollection(doc, 'all', name, () => allNamed(doc, name));
}
// …its supported property names: each element's id and, for one of the named kinds, its name, in tree order, once —
// the engine's (`all_names`)
const allNames = (doc) => dom.allNames(nidOf(doc));
// …"get the all-indexed or named element(s)": an array index's element, any other name's named ones
function allItem(doc, nameOrIndex) {
  if (nameOrIndex === undefined) return null;
  const index = arrayIndex(nameOrIndex);
  return index >= 0 ? allElements(doc)[index] ?? null : allNamedItem(doc, nameOrIndex);
}
const HTMLAllCollection = defineHTMLAllCollection({
  get_length: (all) => allElements(allOf(all).doc).length,
  item: (all, nameOrIndex) => allItem(allOf(all).doc, nameOrIndex),
  namedItem: (all, name) => allNamedItem(allOf(all).doc, name)
});
// …the document's (its [[Call]] of no argument, or an undefined one, null; else of its argument as a string — a Symbol's
// a TypeError, as ToString's)
const allCollectionOf = sameObject('all', (doc) => {
  const all = dom.allCollectionObject(
    HTMLAllCollection.prototype,
    (i) => allElements(doc)[i] ?? null,
    () => allElements(doc).length,
    (name) => allNamedItem(doc, name),
    () => allNames(doc),
    (nameOrIndex) => allItem(doc, nameOrIndex === undefined ? undefined : toDOMString(nameOrIndex))
  );
  // (…its elements read off its slots as an HTMLCollection's are: `live`)
  const slots = makeSlots(all, 'HTMLAllCollection');
  slots.doc = doc;
  slots.live = () => allElements(doc);
  return all;
});

// Document's members (generated/bindings.js): its own steps (`createElementIn`, `documentWrite`, `documentOpen`,
// `importNode`, `adoptNode`, `execCommand`), ParentNode's shared with the other node kinds, and the rest here.
//
// The document `doc` whose editing API is called, an HTML one.
function htmlDocument(doc) {
  if (!isHtmlDocument(doc)) throw new DOMException('An editing command is only for an HTML document.', 'InvalidStateError');
  return doc;
}
// What a command of `doc`'s acts on (execCommand's, queryCommandEnabled's) — the engine's (editing_commands.rs
// `commandTarget`), of its focused element and its own selection: `{control}` a focused text control, `{host}` the root
// editable element the selection is in, null for none — and for any in a document that is not fully active (one with no
// browsing context, whose selection is no window's, or a navigated frame's: Chrome's queryCommandEnabled false).
function commandTarget(doc, commandId) {
  if (!dom.documentFullyActive(nidOf(doc))) return null;
  const active = focusedElementOf(doc);
  const pair = dom.commandTarget(String(commandId), active ? nidOf(active) : -1, realmHooks.selectionState(doc), realmHooks.clipboardPartition());
  const kind = pair[0], node = pair[1];
  return kind === TARGET_CONTROL ? { control: node } : kind === TARGET_HOST ? { host: node } : null;
}
// What `doc`'s selection shows of a command (queryCommandIndeterm's, queryCommandState's, queryCommandValue's) — the
// engine's (command_state.rs), read of the styles as they are now, in the document's own realm: false and the empty
// string for a document with no browsing context, whose selection is no window's.
function commandQuery(doc, what, commandId) {
  const window = defaultViewOf(doc);
  if (window === null) return what === QUERY_VALUE ? '' : false;
  if (window !== globalThis) return hooksOf(window).commandQuery(doc, what, commandId);
  realmHooks.feedStyleEngineSheets();
  const focused = focusedElementOf(doc);
  return dom.commandQuery(what, commandId, realmHooks.selectionState(doc), focused ? nidOf(focused) : -1);
}
realmHooks.commandQuery = commandQuery;
// DocumentOrShadowRoot's `activeElement` (HTML §6.6.4) — the engine's (focus.rs `active_element`): its node document's
// focused element retargeted against it (a document's the outermost host in it: `shadowRoot.activeElement` exposes the
// inner one), none where that is in another tree; with nothing focused — one removed from the tree is focused no more (a
// ProseMirror NodeView rebuilt, a closed popup) — a document's body element, else its document element.
export function activeElementOf(root) {
  const doc = nodeTypeOf(root) === NODE_DOC ? root : nodeDocumentOf(root);
  return doc ? dom.activeElement(nidOf(root), nidOf(doc)) : null;
}
// The view transitions of `doc`'s realm (view-transitions.js), this one's for a document of no window's.
const viewTransitionsOf = (doc) => (hooksOf(defaultViewOf(doc)) ?? realmHooks).viewTransitions;

// The Fullscreen API (fullscreen.rs): DocumentOrShadowRoot's `fullscreenElement`, and the promises of
// `requestFullscreen()` and `exitFullscreen()`, whose steps in parallel are a task here.
function fullscreenElementOf(root) {
  const doc = nodeTypeOf(root) === NODE_DOC ? root : nodeDocumentOf(root);
  return doc ? dom.fullscreenElement(nidOf(root), nidOf(doc)) : null;
}
function requestFullscreen(el) {
  const found = dom.fullscreenRequest(nidOf(el)), doc = nodeDocumentOf(el);
  if (found === REQUEST_INACTIVE) return rejectedPromise(new TypeError("Failed to execute 'requestFullscreen' on 'Element': The document is not fully active."));
  return new IntrinsicPromise((resolve, reject) => {
    queueTask(() => {
      if (dom.fullscreenEnter(nidOf(el), nidOf(doc), found === REQUEST_ALLOWED)) resolve();
      else reject(new TypeError("Failed to execute 'requestFullscreen' on 'Element': The element can not be made fullscreen."));
    });
  });
}
function exitFullscreen(doc) {
  if (!dom.fullscreenCanExit(nidOf(doc))) return rejectedPromise(new TypeError("Failed to execute 'exitFullscreen' on 'Document': The document has no fullscreen element."));
  return new IntrinsicPromise((resolve) => {
    queueTask(() => {
      dom.fullscreenExit(nidOf(doc));
      resolve();
    });
  });
}
// "Run the fullscreen steps": the events this document owes, each at its element, or — where that has left it — at the
// document.
realmHooks.runFullscreenSteps = function () {
  const events = dom.takeFullscreenEvents();
  for (let i = 0; i < events.length; i += 2) {
    const el = events[i + 1];
    const target = el !== null && isConnected(el) && nodeDocumentOf(el) === globalThis.document ? el : globalThis.document;
    fireEvent(target, new Event(events[i] ? 'fullscreenchange' : 'fullscreenerror', { __proto__: null, bubbles: true, composed: true }));
  }
};
// `Document.parseHTMLUnsafe(html)` and `Document.parseHTML(html)`: a new HTML document of it, of what a `sanitizer`
// configuration keeps — parsed as DOMParser's is, with no browsing context (nothing runs, nothing is constructed,
// `<noscript>` is markup), but one that allows declarative shadow roots; its URL about:blank (Chrome).
function documentOfHTML(html, sanitizer) {
  const doc = newHTMLDocument();
  dom.documentToParse(nidOf(doc), 'text/html', undefined, true);
  parseHtmlInto(doc, html, sanitizer);
  return doc;
}
// `location` is [LegacyUnforgeable]: each document's own, defined by its constructor.
// (…the realm's own document answered first: it is a Proxy, every read through which costs)
const { iface: Document, members: defineDocumentUnforgeables } = defineDocument(Node, {
  brand: (o) => (o != null && o === globalThis.document) || (nodeObjectTypeOf(o) === NODE_DOC),
  construct: documentNode,
  // ── DOM
  parseHTMLUnsafe(_, html, options) {
    const input = trustedInput(null, html, options, 'Document parseHTMLUnsafe');
    return documentOfHTML(input.markup, sanitizerOf(input.options, false));
  },
  parseHTML: (_, html, options) => documentOfHTML(html, sanitizerOf(options, true)),
  get_implementation: sameObject('implementation', (doc) => new DOMImplementation(PLATFORM, doc)),
  get_URL: documentURL,
  get_documentURI: documentURL,
  get_compatMode: (doc) => (isQuirksDocument(doc) ? 'BackCompat' : 'CSS1Compat'),
  // (…what its bytes were decoded as, natively — `__dom.decodeDocument` — and UTF-8 for a document made of a string:
  // DOMParser's, `srcdoc`, the initial about:blank, createHTMLDocument's; `charset` and `inputEncoding` legacy aliases)
  get_characterSet: documentEncoding,
  get_charset: documentEncoding,
  get_inputEncoding: documentEncoding,
  get_contentType: (doc) => contentTypeOf(doc) || 'text/html',
  get_doctype: (doc) => relativeOf(doc, RELATIVE_DOCTYPE),
  get_documentElement: documentElementOf,
  // (…its document element where that is an `<svg>`: SVG 2 §4.5.1)
  get_rootElement(doc) {
    const root = documentElementOf(doc);
    return root !== null && namespaceOf(root) === SVG_NS && localNameOf(root) === 'svg' ? root : null;
  },
  // (…whether the document is HTML — which lowercases the search for its HTML elements — bound as the live list is
  // made, so a later change of it does not change the list)
  getElementsByTagName(doc, qualifiedName) {
    const htmlDoc = isHtmlDocument(doc);
    return collectionFor(doc, () => collectByTagName(doc, qualifiedName, htmlDoc), currentEdgeGen);
  },
  getElementsByTagNameNS: (doc, namespace, localName) => collectionFor(doc, () => collectByTagNameNS(doc, namespace, localName), currentEdgeGen),
  getElementsByClassName: (doc, classNames) => collectionFor(doc, () => collectByClassName(doc, classNames)),
  // createElement: the name validated, then ASCII-lowercased in an HTML document only (an XML one keeps its case), never
  // split at a prefix; HTML's namespace in an HTML or XHTML document, none in an XML one. (Its options' `is` is an
  // internal slot, not an attribute.)
  createElement(doc, localName, options) {
    if (!isValidElementLocalName(localName)) {
      throw new DOMException(`Failed to execute 'createElement' on 'Document': The tag name provided ('${localName}') is not a valid name.`, 'InvalidCharacterError');
    }
    const html = isHtmlDocument(doc);
    const ns = html || contentTypeOf(doc) === 'application/xhtml+xml' ? HTML_NS : null;
    const { is, registry } = elementCreationOptions(doc, options, 'createElement');
    return createElementIn(doc, ns, null, html ? asciiLower(localName) : localName, registry, is);
  },
  createElementNS(doc, namespace, qualifiedName, options) {
    const { namespace: ns, prefix, localName } = validateAndExtract(namespace, qualifiedName);
    const { is, registry } = elementCreationOptions(doc, options, 'createElementNS');
    return createElementIn(doc, ns, prefix, localName, registry, is);
  },
  createDocumentFragment: (doc) => nodeMadeFor(doc, NODE_FRAGMENT),
  createTextNode: (doc, data) => nodeMadeFor(doc, NODE_TEXT, data),
  // (…an XML document's only, its data no CDATA section's end)
  createCDATASection(doc, data) {
    if (isHtmlDocument(doc)) throw new DOMException('This operation is not supported for HTML documents.', 'NotSupportedError');
    if (stringIncludes(data, ']]>')) throw new DOMException('String contains an invalid character.', 'InvalidCharacterError');
    return nodeMadeFor(doc, NODE_CDATA, data);
  },
  createComment: (doc, data) => nodeMadeFor(doc, NODE_COMMENT, data),
  // (…its target an XML Name, its data no instruction's end)
  createProcessingInstruction(doc, target, data) {
    checkProcessingInstruction("Failed to execute 'createProcessingInstruction' on 'Document': ", target, data);
    return madeBy(doc, 'processingInstructionNode', target, data, doc);
  },
  importNode,
  adoptNode: (doc, node) => adoptNode(doc, node),
  // (…a detached Attr: its name a Name, ASCII-lowercased in an HTML document)
  createAttribute(doc, localName) {
    if (!isValidAttributeLocalName(localName)) {
      throw new DOMException("'" + localName + "' is not a valid attribute name.", 'InvalidCharacterError');
    }
    return madeBy(doc, 'attributeNode', isHtmlDocument(doc) ? asciiLower(localName) : localName, null, null, '', doc);
  },
  createAttributeNS(doc, namespace, qualifiedName) {
    const { namespace: ns, prefix, localName } = validateAndExtract(namespace, qualifiedName, 'attribute');
    return madeBy(doc, 'attributeNode', localName, ns, prefix, '', doc);
  },
  // createEvent (DOM §4.5): a legacy interface name — ASCII-lowercased, "UİEvent" no "uievent" — to an event of the
  // interface it names, its initialized flag unset (dispatching it before an init*Event is an InvalidStateError).
  createEvent(doc, interfaceName) {
    const legacyName = asciiLower(interfaceName);
    if (!CREATE_EVENT_INTERFACES[legacyName]) throw new DOMException(`Failed to execute 'createEvent' on 'Document': The provided event type ('${interfaceName}') is invalid.`, 'NotSupportedError');
    return madeBy(doc, 'legacyEvent', legacyName);
  },
  createRange: (doc) => madeBy(doc, 'rangeOf', doc),
  // A NodeIterator (DOM §6.1) — DOMPurify walks its sanitising fragment with one — and a TreeWalker (§6.2): the
  // engine's traversals (traversal.rs), which call back into `accept` for each node `whatToShow` shows.
  createNodeIterator: (doc, root, whatToShow, filter) => madeBy(doc, 'nodeIterator', root, whatToShow, filter),
  createTreeWalker: (doc, root, whatToShow, filter) => madeBy(doc, 'treeWalker', root, whatToShow, filter),
  getElementById: (doc, elementId) => findById(doc, elementId),
  get_children: childrenOf,
  get_firstElementChild: firstElementChildOf,
  get_lastElementChild: lastElementChildOf,
  get_childElementCount: childElementCountOf,
  prepend: parentNodePrepend,
  append: parentNodeAppend,
  replaceChildren: parentNodeReplaceChildren,
  moveBefore: parentNodeMoveBefore,
  querySelector: (doc, selectors) => selectFirst(doc, selectors),
  querySelectorAll: matchesFor,
  createExpression: realmMember('createExpression', (doc, expression, resolver) => xpathEvaluatorBase.createExpression(expression, resolver)),
  createNSResolver: (doc, nodeResolver) => nodeResolver,
  evaluate: realmMember('evaluate', (doc, expression, contextNode, resolver, type) => xpathEvaluatorBase.evaluate(expression, contextNode, resolver, type)),
  // (…the live document's registry the global one, an inert document's none, until a scoped registry's
  // `initialize()` associates one)
  get_customElementRegistry: documentRegistry,

  // ── HTML
  // `location` — the window's, for a document that has one, else null; set, it navigates that window (a frame's
  // document its frame, not the top page).
  get_location: (doc) => (defaultViewOf(doc) === null ? null : globalThis.location),
  // (…HTML: its origin's effective domain — a document with no browsing context has its creator's origin (Chrome: a
  // `createHTMLDocument()` one's is the page's host), an about:blank / srcdoc frame's its parent's, an opaque one, a
  // sandboxed document's, none — which a write sets: only a document with a browsing context and a tuple origin may, to
  // its effective domain or a domain it is a subdomain of (no IP address but itself, no public suffix), host-parsed
  // (Chrome's messages).)
  get_domain: (doc) => effectiveDomain(doc) ?? '',
  set_domain(doc, value) {
    const fail = (why) => new DOMException(`Failed to set the 'domain' property on 'Document': ${why}`, 'SecurityError');
    if (defaultViewOf(doc) === null) throw fail('A browsing context is required to set a domain.');
    // (…null once set, else why not, the domain `value` host-parses to and the effective one)
    const refused = dom.setDomain(realmOfDocument(doc), value);
    if (refused === null) {
      for (let i = 0, list = agentGlobals(); i < list.length; i++) hooksOf(list[i]).guardLocation();
      return;
    }
    const why = refused[0], host = refused[1], effective = refused[2];
    if (why === DOMAIN_OPAQUE) throw fail('Assignment is forbidden for sandboxed iframes.');
    if (why === DOMAIN_UNPARSED) throw fail(value === '' ? "'' is an empty domain." : `'${value}' could not be parsed properly.`);
    throw fail(`'${host}' is not a suffix of '${effective}'.`);
  },
  // (…the page that led here — a link's, a form's, as its navigation's request sent it — and none for an address-bar
  // visit, nor for a document no navigation made: Discourse's /login sets its `destination_url` by it)
  get_referrer: (doc) => referrerOf(doc) ?? '',
  // (…the session's cookie store, the engine's (cookie_jar.rs), for the document's URL — its path, its host, its scheme —
  // in this realm's browsing context, whose ancestors make it cross-site or not; none for a cookie-averse document, one
  // without a browsing context — made with none, or no longer its navigable's active one: a frame's after it navigated
  // away (HTML), whose realm's host functions are not its any more either — or of no cookie URL, its URL no HTTP(S) one
  // (`documentCookieURL` null); then — a document of an opaque origin (sandboxed without allow-same-origin) none, a
  // SecurityError: HTML)
  // (…of the document's cookie URL, in the context the engine gives it: referrer.rs `documentCookieURL`)
  get_cookie(doc) {
    const at = cookieAverse(doc) ? null : dom.documentCookieURL(nidOf(doc));
    if (at === null) return '';
    cookieAllowed('read');
    return hostObject.getDocumentCookie(at[0], at[1]) || '';
  },
  set_cookie(doc, value) {
    const at = cookieAverse(doc) ? null : dom.documentCookieURL(nidOf(doc));
    if (at === null) return;
    cookieAllowed('set');
    hostObject.setDocumentCookie(value, at[0], at[1]);
  },
  // (…MM/DD/YYYY HH:MM:SS, local time: the response's Last-Modified, `lastModifiedOf`, else now)
  get_lastModified(doc) {
    const d = new IntrinsicDate(lastModifiedOf(doc) ?? platformDateNow());
    const p = (n) => stringSlice('0' + n, -2);
    return p(d.getMonth() + 1) + '/' + p(d.getDate()) + '/' + d.getFullYear() + ' ' +
           p(d.getHours()) + ':' + p(d.getMinutes()) + ':' + p(d.getSeconds());
  },
  get_readyState: readyStateOf,
  // (…its title element's — an SVG root's first `title` child, else the first HTML `title` in tree order — text,
  // whitespace stripped and collapsed: element_state.rs `document_title`)
  get_title: (doc) => dom.documentTitle(doc),
  // (…that title's text set — one made where there is none: an SVG root's first child, an HTML document's head's last,
  // and with neither a title nor a head, nothing done)
  set_title(doc, value) {
    const place = dom.titlePlace(doc);
    if (place === null) return;
    let title = place[0];
    if (title === null) insertBefore(place[1], title = createElementIn(doc, namespaceOf(place[1]), null, 'title'), place[2]);
    setTextContent(title, value);
  },
  // (…the `dir` of the html element — the document element where it is an HTML `html` one — and none of another's)
  get_dir(doc) {
    const html = htmlElementOf(doc);
    return html ? reflectEnum(html, 'dir', REFLECT_KEYWORDS_DIR) : '';
  },
  set_dir(doc, value) {
    const html = htmlElementOf(doc);
    if (html) setAttribute(html, 'dir', value);
  },
  get_body: bodyOf,
  // (…a `body` or `frameset` — anything else a HierarchyRequestError — in place of the one there, else appended to the
  // document element, which must be)
  set_body(doc, value) {
    const place = dom.bodyPlace(doc, value);
    if (place === null) return;
    if (place === BODY_REFUSED) {
      throw new DOMException(
        "Failed to set the 'body' property on 'Document': The new body element is of type '" + (value ? nodeNameOf(value) : 'null') +
        "'. It must be either a 'BODY' or 'FRAMESET' element.", 'HierarchyRequestError');
    }
    if (place === BODY_NO_DOCUMENT_ELEMENT) {
      throw new DOMException("Failed to set the 'body' property on 'Document': No document element exists.", 'HierarchyRequestError');
    }
    if (place[1] !== null) replaceChild(place[0], value, place[1]);
    else appendChild(place[0], value);
  },
  get_head: headOf,
  get_images: documentCollection('images', BY_IMAGES),
  get_embeds,
  get_all: allCollectionOf,
  get_plugins: get_embeds,
  get_links: documentCollection('links', BY_LINKS),
  get_forms: documentCollection('forms', BY_FORMS),
  get_scripts: documentCollection('scripts', BY_SCRIPTS),
  get_anchors: documentCollection('anchors', BY_ANCHORS),
  get_applets: sameObject('applets', () => liveHTMLCollection(() => pageList())),
  // (…a LIVE NodeList, HTML §3.1.5, of the HTML elements whose `name` is the name, in tree order — the document element
  // among them — re-walked when the tree changes: a move into a shadow tree, a reorder, moveBefore-name-map)
  getElementsByName: (doc, elementName) => madeBy(doc, 'liveNodeList', () => collectBy(doc, BY_NAME, elementName)),
  // (…the `<script>` running, set around `runScript`: bundlers derive their public path from its `src`)
  get_currentScript: currentScriptOf,
  // open(): the document emptied for rewriting; open(url, name, features), the window's open steps, whatever a page made of
  // its `open` — which a document with no window lacks.
  open_unused1_unused2: (doc) => documentOpen(doc),
  open_url_name_features(doc, url, name, features) {
    const steps = hooksOf(defaultViewOf(doc) ?? NO_GLOBAL);
    if (!steps) throw new DOMException("Failed to execute 'open' on 'Document': The document has no window associated.", 'InvalidAccessError');
    return steps.windowOpenSteps(url, name, features);
  },
  close: documentClose,
  write(doc, text) { documentWrite(doc, trustedMarkup(doc, text, 'Document write')); },
  writeln(doc, text) { documentWrite(doc, trustedMarkup(doc, text, 'Document writeln') + '\n'); },
  get_defaultView: defaultViewOf,
  // (…no window manager: a document with a browsing context is visible, one without hidden — Chrome — or one being
  // unloaded, hidden since its pagehide: `realmHooks.hideDocument`; and focused where it is on the focus chain, HTML "has
  // focus steps": a frame's not until the focus is in it — Chrome, measured 2026-10-29)
  hasFocus: (doc) => dom.hasFocus(nidOf(doc)),
  get_visibilityState: (doc) => (documentHidden(doc) ? 'hidden' : 'visible'),
  get_hidden: (doc) => documentHidden(doc),
  // designMode: 'on' or 'off', set ASCII case-insensitively — any other value ignored (HTML's designMode setter steps).
  // (…the engine's, which makes the document element an editing host: STATE_DESIGN_MODE) Turned on, the document's active
  // range is reset to its start and its document element focused — as Firefox does; Chrome does neither.
  // A frame's document element, though, is focused only where the frame's document has the focus already — a deliberate
  // divergence from the setter's steps, which run the focusing steps for a frame's too and would take a page's field's
  // focus to the frame whose editor turns design mode on as it loads: Chrome and Firefox both decline to move it there
  // (exec_command_host_spec.rb holds it). A top-level document's is focused as the steps say, as Firefox does.
  get_designMode: (doc) => (hasState(doc, STATE_DESIGN_MODE) ? 'on' : 'off'),
  set_designMode(doc, value) {
    const mode = asciiLower(value);
    if (mode === 'off') setStateBit(doc, STATE_DESIGN_MODE, false);
    if (mode !== 'on' || hasState(doc, STATE_DESIGN_MODE)) return;
    setStateBit(doc, STATE_DESIGN_MODE, true);
    const range = realmHooks.activeRange(doc);
    if (range) {
      setRangeBoundary(range, doc, 0, 'start');
      setRangeBoundary(range, doc, 0, 'end');
    }
    const root = documentElementOf(doc);
    if (root === null) return;
    const win = defaultViewOf(doc);
    const inFrame = win !== null && hooksOf(win)?.frameContainer != null;
    if (!inFrame || dom.hasFocus(nidOf(doc))) focusElement(root);
  },
  // The editing APIs, an XML document's throwing (Chrome, Firefox; WPT editing/other/non-html-document).
  execCommand(doc, commandId, showUI, value) {
    const markup = asciiLower(commandId) === 'inserthtml' ? trustedHTML(htmlDocument(doc), value, 'Document execCommand') : trustedText(value);
    return execCommand(htmlDocument(doc), commandId, markup);
  },
  // (…the commands `execCommand` runs — editing_commands.rs `command_support` — enabled where the selection is in an
  // editing host, a text control's only where it is one a text control takes (Chrome); their state, value and
  // indeterminacy the engine's: command_state.rs `commandQuery`)
  queryCommandSupported: (doc, commandId) => htmlDocument(doc) && dom.commandSupport(commandId) >= 0,
  queryCommandEnabled: (doc, commandId) => commandTarget(htmlDocument(doc), commandId) !== null,
  queryCommandState: (doc, commandId) => commandQuery(htmlDocument(doc), QUERY_STATE, commandId),
  queryCommandIndeterm: (doc, commandId) => commandQuery(htmlDocument(doc), QUERY_INDETERM, commandId),
  queryCommandValue: (doc, commandId) => commandQuery(htmlDocument(doc), QUERY_VALUE, commandId),
  get_fgColor: (doc) => bodyColorOf(doc, 'text'),
  set_fgColor(doc, value) { setBodyColor(doc, 'text', value); },
  get_linkColor: (doc) => bodyColorOf(doc, 'link'),
  set_linkColor(doc, value) { setBodyColor(doc, 'link', value); },
  get_vlinkColor: (doc) => bodyColorOf(doc, 'vlink'),
  set_vlinkColor(doc, value) { setBodyColor(doc, 'vlink', value); },
  get_alinkColor: (doc) => bodyColorOf(doc, 'alink'),
  set_alinkColor(doc, value) { setBodyColor(doc, 'alink', value); },
  get_bgColor: (doc) => bodyColorOf(doc, 'bgcolor'),
  set_bgColor(doc, value) { setBodyColor(doc, 'bgcolor', value); },
  // (…the Netscape event model's, which do nothing)
  clear() {},
  captureEvents() {},
  releaseEvents() {},
  get_activeElement: activeElementOf,
  get_styleSheets: styleSheetListOf,
  // `adoptedStyleSheets` — the constructed sheets adopted (Lit and Stencil push `new CSSStyleSheet()`s): only the
  // active document's feed its cascade.
  observe_adoptedStyleSheets: adoptedSheetSteps,
  // ── CSSOM View: hit-testing through the layout (`elementFromPoint` the topmost box under the point — ProseMirror's
  // `posAtCoords` resolves a click by it), and the viewport's scroll root: the root element in standards mode, the body
  // in quirks mode unless it is potentially scrollable (CSSOM View §scrollingElement; Chrome: then none) — the engine's
  // (scroll_boxes.rs `scrolling_element`)
  elementFromPoint: (doc, x, y) => elementFromPointIn(doc, x, y),
  elementsFromPoint: (doc, x, y) => elementsFromPointIn(doc, x, y),
  caretPositionFromPoint: (doc, x, y, options) => caretPositionFromPointIn(doc, x, y, options),
  caretRangeFromPoint: (doc, x, y) => caretRangeFromPointIn(doc, x, y),
  get_scrollingElement: (doc) => styleEngineScrollingElement(doc),
  // ── The rest: Fonts (one FontFaceSet a document, always ready: fonts load on demand), Web Animations (the
  // document's animations, in composite order, and the driver's clock as its timeline), the Selection API's (its own,
  // where it has a browsing context), and what there is none of here — Picture-in-Picture, pointer lock — or nothing to
  // ask — the Storage Access API's, every access granted
  get_fonts: (doc) => realmHooks.documentFonts(doc),
  getAnimations: (doc) => animationsForRoot(doc),
  get_timeline: sameObject('timeline', () => documentTimeline),
  getSelection: (doc) => realmHooks.getSelection(doc),
  get_fullscreenElement: fullscreenElementOf,
  startViewTransition(doc, options) {
    const { update, types } = typeof options === 'function' ? { update: options, types: null } : options;
    return viewTransitionsOf(doc).start(update, types ?? NO_ARGUMENTS, !documentHidden(doc));
  },
  get_activeViewTransition: (doc) => (defaultViewOf(doc) === null ? null : viewTransitionsOf(doc).active()),
  get_fullscreenEnabled: (doc) => dom.fullscreenEnabled(nidOf(doc)),
  get_fullscreen: (doc) => fullscreenElementOf(doc) !== null,
  exitFullscreen,
  get_pictureInPictureElement: () => null,
  exitPictureInPicture: () => resolvedPromise(),
  get_pointerLockElement: () => null,
  exitPointerLock() {},
  hasStorageAccess: () => resolvedPromise(true),
  requestStorageAccess: () => resolvedPromise(),
  hasUnpartitionedCookieAccess: () => resolvedPromise(true),
  // (…GlobalEventHandlers' and Document's own: IDL attributes only — no content attribute is one of a document's)
  installEventHandlers: installEventHandlerAttrs
});
// XMLDocument (DOM §4.5.1; generated/bindings.js `classOnly`) — the document `document.implementation.createDocument`
// returns (and a clone of one), made by the platform alone. It has no browsing context (so `location` is null) and is
// XML-typed (the content type its maker sets makes isHtmlDocument false → case-sensitive element/attribute handling,
// per spec). Its brand is its own flag: a document is a node, no slotted object.
registerInterface('XMLDocument', (o) => isNodeObject(o) && isXMLDocumentObject(o) === true);
const XMLDocument = defineXMLDocument(Document, {});
export function newXMLDocument() {
  return documentNode(XMLDocument);
}
// …and HTMLDocument, an HTML document's as Chrome and Firefox make each — a navigation's, a parse's, a template's
// contents' — but one of `new Document()`; an alias of Document to HTML §3.1.1.
registerInterface('HTMLDocument', (o) => isNodeObject(o) && isHTMLDocumentObject(o) === true);
const HTMLDocument = defineHTMLDocument(Document, {});
export function newHTMLDocument() {
  return documentNode(HTMLDocument);
}
// The content type `type` of the document a navigation makes, and its interface: an XML one's XMLDocument — but an
// `application/xhtml+xml` one's HTMLDocument, as Firefox and the alias have it (an XMLDocument in Chrome). Set
// on the object a script took of the initial about:blank, too, whose Window the document keeps (CLAUDE.md: one document
// per realm), where the browsers' is an HTMLDocument still.
export function setLoadedType(doc, type) {
  setContentType(doc, type);
  const prototype = (isXMLDocumentObject(doc) ? XMLDocument : HTMLDocument).prototype;
  if (objectGetPrototypeOf(doc) !== prototype) reflectSetPrototypeOf(doc, prototype);
}

// The realm's window's document (documents.rs `windowDocumentMade`), with the skeleton every load grafts onto: a
// library that captures `documentElement` as it runs keeps it.
export function createWindowDocument() {
  const doc = newHTMLDocument();
  dom.windowDocumentMade(doc, registryCodeOf(globalCERegistry), globalCERegistry);
  engineWritten();
  return doc;
}

// Live ranges (DOM §5.5): their boundary points are the engine's (ranges.rs), every live range of the isolate's, wherever
// its tree — a range a script dropped goes with its object. The DOM's mutations run their steps on them there: an edge
// written runs the insert and remove steps (tree.js), and these hand over a character-data change and a split, whichever
// realm's code made it (the engine's steps return at once with no range).
export { RANGE_START, RANGE_END, RANGE_BOTH };
// A range's start, end or both is (`node`, `offset`).
export function setRangePoint(range, which, node, offset) {
  dom.rangeSet(range, which, node, boundaryNid(node), offset);
  rangeMoved(range);
}
// …and where the range is the selection's, the selection changed with it: a selectionchange (Selection API: "the
// associated range's boundary point is mutated either by the user or the content script"), and what a line-wise move
// left the caret with ends (layout.js `forgetCaretMove`).
function rangeMoved(range) {
  if (!realmHooks.isSelectionRange?.(range)) return;
  forgetCaretMove();
  realmHooks.selectionRangeMoved();
}
// `node`'s slot, as a boundary point names it: an Attr — no tree's — gets one the first time it is a boundary.
export function boundaryNid(node) {
  if (nidOf(node) == null || nidOf(node) < 0) registerNativeNode(node);
  return nidOf(node);
}
// A node's parent in its node tree — none for a shadow root, whose `parentOrHostOf` is its host.
function treeParent(node) {
  return isShadowRoot(node) ? null : parentOrHostOf(node);
}
// NodeIterator and TreeWalker (DOM §6.1-2): their bindings generated from their IDL, the traversals each member runs
// the engine's (traversal.rs), which calls back into the filter for each node `whatToShow` shows. A traverser's state,
// in its slots: the root, `whatToShow`, the filter and its active flag, and where it is — a TreeWalker's current node;
// a NodeIterator's reference, and whether it is before it, the engine's (node_iterators.rs, which runs the pre-removing
// steps of every removal on them), held by its handle (`iter`).
const NodeFilterBinding = defineNodeFilter();
const NodeIteratorBinding = defineNodeIterator({
  init(it, root, whatToShow, filter) {
    const iter = new dom.NodeIteratorBase();
    dom.iteratorInit(iter, boundaryNid(root));
    objectAssign(it, { root, whatToShow, filter, active: false, iter });
  },
  get_root(it) { return it.root; },
  get_referenceNode(it) { return dom.iteratorReference(it.iter); },
  get_pointerBeforeReferenceNode(it) { return dom.iteratorBefore(it.iter); },
  get_whatToShow(it) { return it.whatToShow; },
  get_filter(it) { return it.filter; },
  nextNode(it) { return nodeIteratorTraverse(it, true); },
  previousNode(it) { return nodeIteratorTraverse(it, false); },
  detach() {}
});
const TreeWalkerBinding = defineTreeWalker({
  init(tw, root, whatToShow, filter) {
    objectAssign(tw, { root, whatToShow, filter, active: false, current: root });
  },
  get_root(tw) { return tw.root; },
  get_whatToShow(tw) { return tw.whatToShow; },
  get_filter(tw) { return tw.filter; },
  get_currentNode(tw) { return tw.current; },
  set_currentNode(tw, node) { tw.current = node; },
  parentNode(tw) { return treeWalkerTraverse(tw, TRAVERSE_PARENT_NODE, 'parentNode'); },
  firstChild(tw) { return treeWalkerTraverse(tw, TRAVERSE_FIRST_CHILD, 'firstChild'); },
  lastChild(tw) { return treeWalkerTraverse(tw, TRAVERSE_LAST_CHILD, 'lastChild'); },
  previousSibling(tw) { return treeWalkerTraverse(tw, TRAVERSE_PREVIOUS_SIBLING, 'previousSibling'); },
  nextSibling(tw) { return treeWalkerTraverse(tw, TRAVERSE_NEXT_SIBLING, 'nextSibling'); },
  previousNode(tw) { return treeWalkerTraverse(tw, TRAVERSE_PREVIOUS_NODE, 'previousNode'); },
  nextNode(tw) { return treeWalkerTraverse(tw, TRAVERSE_NEXT_NODE, 'nextNode'); }
});
// Where the engine says a traversal is (traversal.rs `answer_value`): 0 for nowhere, else `[1, node]`.
const traversalStatus = (answer) => (answer === 0 ? 0 : answer[0]);
// A TreeWalker's traversal `kind` (`member`, by name) from its current node: the node it finds — the walker's current
// node then — or null.
function treeWalkerTraverse(tw, kind, member) {
  const filter = tw.filter && ((at) => {
    const was = tw.current;
    const result = filterNode(tw, at, member, 'TreeWalker');
    // (…a filter that sets the walker's current node: the traversal reads it as it goes on)
    if (tw.current !== was) dom.traverseCurrent(boundaryNid(tw.current));
    return result;
  });
  const answer = dom.traverse(kind, boundaryNid(tw.root), boundaryNid(tw.current), tw.whatToShow, filter);
  if (traversalStatus(answer) === 0) return null;
  return tw.current = answer[1];
}
// DOM NodeIterator "traverse" (forward = nextNode, else previousNode), the engine's: the node the filter accepts, the
// iterator's reference moving to it — or to where a removal while the filter ran moved it (as Chrome and Firefox do:
// the spec has the reference land on the removed node).
function nodeIteratorTraverse(it, forward) {
  let found = null;
  const filter = it.filter && ((node) => {
    found = node;
    return filterNode(it, node, forward ? 'nextNode' : 'previousNode', 'NodeIterator');
  });
  const node = dom.iteratorTraverse(it.iter, forward, it.whatToShow, filter);
  if (node === null) return null;
  return it.filter ? found : node;
}
// DOM "filter" (§6): the traverser's filter's answer for a node its `whatToShow` shows — FILTER_ACCEPT (1), FILTER_REJECT
// (2, its subtree as well) or FILTER_SKIP (3). Its active flag refuses a filter that traverses it again (step 1, thrown
// before the flag is set, so not made an error of the filter's realm); a filter of a realm whose document is no longer
// fully active (webidl.js `callbackRetired`: its frame removed or navigated, its window closed) is not called but thrown
// at as it would be called, the traverser's own realm's or not, as Chrome and Firefox do (dom-exception.js
// `retiredCallbackError`); what the filter throws is of the filter's realm, as the operation runs with its [[Realm]]
// current.
function filterNode(traverser, node, member, iface) {
  if (traverser.active) {
    throw new DOMException(`Failed to execute '${member}' on '${iface}': The filter is already active.`, 'InvalidStateError');
  }
  if (callbackRetired(traverser.filter)) {
    throw retiredCallbackError(`Failed to execute '${member}' on '${iface}': `);
  }
  traverser.active = true;
  try {
    return NodeFilterBinding.acceptNode(traverser.filter, node);
  } catch (e) {
    throw realmHooks.realmizeCallbackError(traverser.filter, e);
  } finally {
    traverser.active = false;
  }
}
// The "length of a node" (DOM §4.2): a DocumentType is 0, a CharacterData node its data's length, any other node its
// child count — the engine's, never a `data` getter a page may replace.
export const nodeLength = (node) => dom.nodeLength(boundaryNid(node));
// "Set the start/end of a range" (DOM §5.5): the boundary node + offset validated (a doctype has no boundary point, an
// offset past the node's length none in it), then the boundary set, the *other* boundary collapsed onto it where the new
// one would cross it or land in another tree.
function setRangeBoundary(range, node, offset, which) {
  checkRangePoint(which === 'start' ? 'setStart' : 'setEnd', node, offset);
  // (…and the other point with it where it would be in another tree, or on the wrong side: ranges.rs)
  dom.rangeSetPoint(range, which === 'start' ? RANGE_START : RANGE_END, node, boundaryNid(node), offset);
  rangeMoved(range);
}
// AbstractRange, NodeRange, Range and StaticRange (DOM §5.3-5.6), generated from their IDL. A Range's object is the engine's: made
// by `__dom.RangeBase` (ranges.rs), a wrapper of a handle holding its boundary points' containers, for the class being
// constructed — as a node's is by NodeBase — which exists from a realm on, not in the snapshot, where a range no realm's
// page ever sees is a plain object. A StaticRange's points are its own state, set as it is made and never moved.
// (…the engine's range or a static one, whose points are its slots')
const staticRangeOf = (o) => slotsOf(o, 'StaticRange');
const isNodeRange = (o) => IS_RANGE(o) || IS_STATIC_RANGE(o);
registerInterface('AbstractRange', isNodeRange);
registerInterface('NodeRange', isNodeRange);
const AbstractRange = defineAbstractRange({
  get_startOffset: (range) => staticRangeOf(range)?.startOffset ?? dom.rangeOffset(range, RANGE_START),
  get_endOffset: (range) => staticRangeOf(range)?.endOffset ?? dom.rangeOffset(range, RANGE_END),
  get_collapsed(range) {
    const s = staticRangeOf(range);
    return s ? s.startContainer === s.endContainer && s.startOffset === s.endOffset : dom.rangeCollapsed(range);
  }
});
const NodeRange = defineNodeRange(AbstractRange, {
  get_startContainer: (range) => staticRangeOf(range)?.startContainer ?? dom.rangeContainer(range, RANGE_START),
  get_endContainer: (range) => staticRangeOf(range)?.endContainer ?? dom.rangeContainer(range, RANGE_END)
});

// A live range's start and end, [node, offset], and whether it is collapsed — the engine's, as the platform reads them,
// never through the members a page may replace.
export const rangeStart = (range) => [dom.rangeContainer(range, RANGE_START), dom.rangeOffset(range, RANGE_START)];
export const rangeEnd = (range) => [dom.rangeContainer(range, RANGE_END), dom.rangeOffset(range, RANGE_END)];
export const rangeCollapsed = (range) => dom.rangeCollapsed(range);
// …and the points of a range, live or static, as the engine names them: `[start nid, offset, end nid, offset]`.
export function rangePoints(range) {
  const s = staticRangeOf(range);
  if (s) return [boundaryNid(s.startContainer), s.startOffset, boundaryNid(s.endContainer), s.endOffset];
  const start = rangeStart(range), end = rangeEnd(range);
  return [boundaryNid(start[0]), start[1], boundaryNid(end[0]), end[1]];
}

// A Range is collapsed at (the relevant document, 0) as it is made — `new Range()`'s global's document, or the one
// `createRange()` was asked of (`newRange`).
function rangeAt(newTarget, doc) {
  const self = reflectConstruct(dom.RangeBase, NO_ARGUMENTS, newTarget);
  setRangePoint(self, RANGE_BOTH, doc, 0);
  return self;
}
export const newRange = (doc) => rangeAt(Range, doc || globalThis.document);
// (…any realm's, which the engine knows by its handle; in the snapshot, this realm's alone)
const IS_RANGE = (o) => (dom ? dom.isRange(o) : o instanceof Range);
// "Set the start/end before/after a node": the boundary (node's parent, node's index [+1]) — a parentless node has no
// valid boundary, an InvalidNodeTypeError.
function boundaryRelativeToNode(range, node, which, after) {
  const fn = (which === 'start' ? 'setStart' : 'setEnd') + (after ? 'After' : 'Before');
  const parent = treeParent(node);
  if (!parent) {
    throw new DOMException(`Failed to execute '${fn}' on 'Range': the node has no parent.`, 'InvalidNodeTypeError');
  }
  setRangeBoundary(range, parent, childIndexOf(parent, node) + (after ? 1 : 0), which);
}
// (…a point's node a doctype, or its offset past the node's length, an error of `member`'s: the engine's, as a
// selection's are refused)
function checkRangePoint(member, node, offset) {
  switch (dom.rangePointError(boundaryNid(node), offset)) {
    case POINT_DOCTYPE: throw new DOMException(`Failed to execute '${member}' on 'Range': the node is a doctype.`, 'InvalidNodeTypeError');
    case POINT_PAST_LENGTH: throw new DOMException(`Failed to execute '${member}' on 'Range': the offset ${offset} is larger than the node's length.`, 'IndexSizeError');
  }
}
// The document a range's start is in, whose realm what a member of the range makes is of (Chrome).
function rangeDocument(range) {
  const node = dom.rangeContainer(range, RANGE_START);
  return nodeTypeOf(node) === NODE_DOC ? node : nodeDocumentOf(node);
}
export const Range = defineRange(NodeRange, {
  brand: IS_RANGE,
  construct: (newTarget) => rangeAt(newTarget, globalThis.document),
  // (…the engine's: one of the start container's inclusive ancestors)
  get_commonAncestorContainer: (range) => dom.rangeCommonAncestor(range),
  setStart: (range, node, offset) => setRangeBoundary(range, node, offset, 'start'),
  setEnd: (range, node, offset) => setRangeBoundary(range, node, offset, 'end'),
  setStartBefore: (range, node) => boundaryRelativeToNode(range, node, 'start', false),
  setStartAfter: (range, node) => boundaryRelativeToNode(range, node, 'start', true),
  setEndBefore: (range, node) => boundaryRelativeToNode(range, node, 'end', false),
  setEndAfter: (range, node) => boundaryRelativeToNode(range, node, 'end', true),
  collapse(range, toStart) {
    const from = toStart ? RANGE_START : RANGE_END;
    setRangePoint(range, toStart ? RANGE_END : RANGE_START, dom.rangeContainer(range, from), dom.rangeOffset(range, from));
  },
  // (…`node` within its parent: (parent, index) to (parent, index + 1); a parentless node an InvalidNodeTypeError)
  selectNode(range, node) {
    const parent = treeParent(node);
    if (!parent) {
      throw new DOMException("Failed to execute 'selectNode' on 'Range': the node has no parent.", 'InvalidNodeTypeError');
    }
    const index = childIndexOf(parent, node);
    setRangePoint(range, RANGE_START, parent, index);
    setRangePoint(range, RANGE_END, parent, index + 1);
  },
  // (…the whole of `node`: (node, 0) to (node, length); a doctype has no contents to select)
  selectNodeContents(range, node) {
    if (nodeTypeOf(node) === NODE_DOCTYPE) {
      throw new DOMException("Failed to execute 'selectNodeContents' on 'Range': the node is a doctype.", 'InvalidNodeTypeError');
    }
    setRangePoint(range, RANGE_START, node, 0);
    setRangePoint(range, RANGE_END, node, nodeLength(node));
  },
  // (…`how` one of the four constants, else a NotSupportedError; ranges of two trees a WrongDocumentError)
  compareBoundaryPoints(range, how, other) {
    if (how > 3) {
      throw new DOMException("Failed to execute 'compareBoundaryPoints' on 'Range': the comparison method must be 0, 1, 2 or 3.", 'NotSupportedError');
    }
    const order = dom.rangeCompareBoundaries(range, how, other);
    if (order === null) throw new DOMException('The two Ranges are not in the same tree.', 'WrongDocumentError');
    return order;
  },
  deleteContents: (range) => deleteRangeContents(range),
  extractContents: (range) => extractRangeContents(range),
  cloneContents: (range) => cloneRangeContents(range),
  insertNode: (range, node) => insertNodeInRange(range, node),
  surroundContents: (range, newParent) => surroundRangeContents(range, newParent),
  cloneRange(range) {
    const doc = rangeDocument(range);
    const r = madeBy(doc, 'rangeOf', doc);
    setRangePoint(r, RANGE_START, dom.rangeContainer(range, RANGE_START), dom.rangeOffset(range, RANGE_START));
    setRangePoint(r, RANGE_END, dom.rangeContainer(range, RANGE_END), dom.rangeOffset(range, RANGE_END));
    return r;
  },
  // (…a no-op in today's DOM)
  detach() {},
  // (…a point in another tree false, not an error, as comparePoint's is)
  isPointInRange(range, node, offset) {
    const where = dom.rangeComparePoint(range, boundaryNid(node), offset);
    if (where === null) return false;
    checkRangePoint('isPointInRange', node, offset);
    return where === 0;
  },
  comparePoint(range, node, offset) {
    const where = dom.rangeComparePoint(range, boundaryNid(node), offset);
    if (where === null) throw new DOMException('The node provided is in a different tree than this Range.', 'WrongDocumentError');
    checkRangePoint('comparePoint', node, offset);
    return where;
  },
  intersectsNode: (range, node) => rangeIntersectsNode(range, node),
  // (…the text of the Text nodes it contains, the boundary ones sliced by their offsets: ranges.rs `rangeText`)
  stringify: (range) => dom.rangeText(range),
  // CSSOM View's: the client rects of what it selects (layout.js `rangeRectsOf`), and the one rect around them — the
  // engine's (`rangeBoundingRectOf`).
  getClientRects: realmMember('rangeClientRects', (range) => rectList(listMap(rangeRectsOf(range), (r) => new DOMRect(r[0], r[1], r[2], r[3]))), rangeDocument),
  getBoundingClientRect: realmMember('rangeBoundingRect', (range) => {
    const r = rangeBoundingRectOf(range);
    return new DOMRect(r[0], r[1], r[2], r[3]);
  }, rangeDocument),
  createContextualFragment: (range, html) => createContextualFragment(range, trustedLegacyInput(dom.rangeContainer(range, RANGE_START), html, 'Range createContextualFragment', true))
});
// `createContextualFragment(html)` (DOM Parsing), of the `input` that is: it parsed as a fragment in the context of the
// range's start node — an element, a Text's or a Comment's parent element (`fragmentContextOf`) — by the fragment parsing
// algorithm of its document, the XML one in an XML document; owned by that document, its scripts, with
// `input.runScripts`, to run once the fragment is inserted, unlike innerHTML's — but for an XML parse's, already started
// (HTML "If the parser was created as part of the XML fragment parsing algorithm, then the element's already started must
// be set to true"; so Chrome, where Firefox runs them).
function createContextualFragment(range, input) {
  const node = dom.rangeContainer(range, RANGE_START);
  const doc  = rangeDocument(range);
  const realm = makingRealmOf(doc);
  if (realm !== null) return inRealm(realm, 'createContextualFragment', range, input);
  const frag = nodeMadeFor(doc, NODE_FRAGMENT);
  const at = nodeTypeOf(node) === NODE_TEXT || nodeTypeOf(node) === NODE_CDATA || nodeTypeOf(node) === NODE_COMMENT ? parentOrHostOf(node) : node;
  // (…its elements of its context's registry, a template's its contents' — a body made for it its document's, HTML's
  // "create an element")
  const ctx = fragmentContextOf(at, doc), registryOf = isHtml(ctx, 'template') ? templateContent(ctx) : ctx;
  for (let i = 0, list = isHtmlDocument(doc) ? parseFragment(input, ctx, false, registryOf) : parseXmlFragment(markupOf(input), ctx, registryOf); i < list.length; i++) {
    const c = list[i];
    appendChild(frag, c);
  }
  // (…owned by the start node's document: parseFragment and createDocumentFragment fall back to the main one, so a
  // range in a createHTMLDocument / DOMParser document would hand back nodes of another)
  adoptNode(doc, frag);
  // A context INSIDE template content parses its fragment in the template-contents "document": the tracking sentinel
  // re-stamped (the hops above re-pointed it) — the start container may be the template content fragment itself.
  if (ceRegistryOf(registryOf) === TRACKING_NULL) {
    restampRegistries(frag, REGISTRY_UNSET, TRACKING_NULL, true);
  } else {
    // (…its custom elements' upgrades enqueued by their registry, which run as the call returns)
    ceEnqueueUpgradesIn(frag);
  }
  return frag;
}
// …the context of insertAdjacentHTML's and createContextualFragment's parse (DOM Parsing): `node` where it is an element
// but an HTML document's `html`, else a new `body` of `doc` — whose mode, scripting flag and registry are its document's.
function fragmentContextOf(node, doc) {
  return node && nodeTypeOf(node) === NODE_ELEMENT && !(isHtmlDocument(doc) && isHtml(node, 'html')) ? node : createElementIn(doc, HTML_NS, null, 'body');
}
// `insertNode(node)`: `node` inserted at the range's start — a Text start node split at the offset, the node put
// before its second half; an element's, at child index `startOffset` (range_contents.rs `rangeInsertNode`) — the changes
// it made finished here, in order, then a collapsed range's end put after it.
function insertNodeInRange(range, node) {
  const made = dom.rangeInsertNode(range, node, CHANGE_STEPS);
  // (…none where a step threw, its exception the page's)
  if (made === undefined) return;
  finishChanges(made, 3);
  insertedInRange(range, made);
}
// …past the parent's end, where a script it ran took that much out of it, an error.
function insertedInRange(range, made) {
  if (made[0] !== null) throw made[0];
  if (dom.rangeCollapsed(range)) setRangeBoundary(range, made[1], made[2], 'end');
}
// `surroundContents(newParent)`: the contents extracted, wrapped in `newParent` — emptied first — put where they were,
// and selected; refused for a non-Text node partially selected, or a Document, DocumentType or DocumentFragment the
// parent. The engine's up to the append (range_contents.rs `rangeSurroundContents`): the changes it made finished here,
// in order — even where the insertion of `newParent` then refused it, after the extraction — with the copies' cloning
// steps and their custom elements upgraded, as an extraction's. Then the fragment appended to `newParent` (a Text node
// or a Comment refusing it) and the range selecting it, each step finished before the next.
function surroundRangeContents(range, newParent) {
  const made = dom.rangeSurroundContents(range, newParent, CHANGE_STEPS);
  if (made === undefined) {
    throwCloneException();
    return;
  }
  engineWritten();
  const copiesAt = finishChanges(made, 4);
  for (let i = copiesAt; i < made.length; i += 3) {
    bindingsCloningSteps(made[i], made[i + 1], made[i + 2]);
    if (isHtml(made[i + 1], 'select')) finalizeSelectOptions(made[i + 1], FINALIZE_CLONED);
  }
  throwCloneException();
  upgradeCopies(made, copiesAt);
  insertedInRange(range, made);
  appendChild(newParent, made[3]);
  const parent = treeParent(newParent);
  // (…a script `newParent` was, or an insertion ran, took it out: `selectNode`'s refusal)
  if (!parent) throw new DOMException("Failed to execute 'surroundContents' on 'Range': the node has no parent.", 'InvalidNodeTypeError');
  const index = childIndexOf(parent, newParent);
  setRangePoint(range, RANGE_START, parent, index);
  setRangePoint(range, RANGE_END, parent, index + 1);
}

// A StaticRange: its points as its init gives them — any offsets, checked against nothing — a DocumentType or Attr no
// container. Consumed by input-events libraries through getTargetRanges().
const IS_STATIC_RANGE = (o) => staticRangeOf(o) !== undefined;
export const StaticRange = defineStaticRange(NodeRange, {
  construct(slots, init) {
    const sc = init.startContainer, ec = init.endContainer;
    if (nodeTypeOf(sc) === NODE_DOCTYPE || nodeTypeOf(sc) === NODE_ATTRIBUTE || nodeTypeOf(ec) === NODE_DOCTYPE || nodeTypeOf(ec) === NODE_ATTRIBUTE) {
      throw new DOMException("Failed to construct 'StaticRange': a DocumentType or Attr node may not be a container.", 'InvalidNodeTypeError');
    }
    slots.startContainer = sc;
    slots.startOffset = init.startOffset;
    slots.endContainer = ec;
    slots.endOffset = init.endOffset;
  }
});

// Range's `intersectsNode` (DOM §5.5), the engine's (ranges.rs).
function rangeIntersectsNode(range, node) {
  return dom.rangeIntersectsNode(range, boundaryNid(node));
}

// A Range's contents as an HTML string — the text/html flavor a rich cut or copy writes to the clipboard, so a later
// paste can round-trip the markup: a clone of them, its children serialized in what holds them (the engine's).
function serializeRangeHtml(range) {
  try {
    return dom.clipboardMarkup(nidOf(cloneRangeContents(range)), boundaryNid(rangeStart(range)[0]), boundaryNid(rangeEnd(range)[0]), nidOf(nodeDocumentOf(rangeStart(range)[0])) ?? -1);
  } catch (_) { return ''; }
}
// The document's selection written to the clipboard (a text control's is the engine's own to write): its text and its
// markup — what is empty held in no flavor, nothing selected leaving the clipboard as it was.
function writeSelectionToClipboard(doc) {
  const flavors = selectionFlavors(doc);
  if (flavors !== null) dom.clipboardWriteSelected(realmHooks.clipboardPartition(), flavors[1], flavors[0]);
}
// …the markup and the text of what is selected in the document, null for nothing: what a drag of it holds too.
export function selectionFlavors(doc) {
  const range = realmHooks.selectionRange(doc);
  if (range === null || rangeCollapsed(range)) return null;
  const startPoint = rangeStart(range), startNode = startPoint[0], startOffset = startPoint[1];
  const endPoint = rangeEnd(range), endNode = endPoint[0], endOffset = endPoint[1];
  const text = styleEngineRangeText(boundaryNid(startNode), startOffset, boundaryNid(endNode), endOffset);
  return [serializeRangeHtml(range), text ?? dom.rangeText(range)];
}
// …the markup of a node, as a selection of it alone has: a dragged link's, an image's.
export function markupOfNode(node) {
  const range = newRange(nodeDocumentOf(node)), parent = parentNodeOf(node), index = childIndexOf(parent, node);
  setRangePoint(range, RANGE_START, parent, index);
  setRangePoint(range, RANGE_END, parent, index + 1);
  return serializeRangeHtml(range);
}
// The read-only DataTransfer an `insertFromPaste` InputEvent carries into an editing host: getData reads the flavors the
// engine gives it (system_clipboard.rs `paste_strings`) back, and its files are the clipboard's images (`types` "Files",
// Chrome, Firefox); setData and clearData doing nothing (Input Events §4).
function readOnlyPasteTransfer() {
  const dt = new DataTransfer();
  dom.clipboardFillStore(dataTransferStore(dt), realmHooks.clipboardPartition(), true);
  for (let i = 0, list = hostSteps.clipboardFiles(); i < list.length; i++) { const f = list[i]; dt.items.add(f); }
  setDataTransferMode(dt, 'read-only');
  return dt;
}
// A paste event's DataTransfer, read-only: the clipboard's flavors, and its files (`types` then includes "Files":
// Discourse's `clipboardHelpers` gates an upload on it). A cut's or a copy's is one the page may write: empty, read/write.
function clipboardEventData(kind) {
  const dt = new DataTransfer();
  setEffectAllowed(dt, 'uninitialized');
  if (kind !== 'paste') return dt;
  dom.clipboardFillStore(dataTransferStore(dt), realmHooks.clipboardPartition(), false);
  for (let i = 0, list = hostSteps.clipboardFiles(); i < list.length; i++) { const f = list[i]; dt.items.add(f); }
  setDataTransferMode(dt, 'read-only');
  return dt;
}
// (…range_contents.rs: what is made of the contents, and why it throws)
const CONTENTS_MODES = { clone: 0, extract: 1, delete: 2 };
// The shared DOM algorithm for Range cloneContents / extractContents / deleteContents (DOM §5.5), the engine's whole
// (range_contents.rs) — `mode` 'clone' copies the contained nodes into a returned fragment, the tree unchanged;
// 'extract' moves them into one; 'delete' removes them, no fragment. The changes it made are finished here, in order,
// the copies' own cloning steps run, a clone's custom elements upgraded (its shadow trees' with it: `cloneNode`'s), and
// for the mutating modes the range collapsed where it says — its start, or after its first partially contained child.
function processRangeContents(range, mode) {
  const startPoint = rangeStart(range), sc = startPoint[0], so = startPoint[1];
  const endPoint = rangeEnd(range), ec = endPoint[0], eo = endPoint[1];
  const made = dom.processRangeContents(boundaryNid(sc), so, boundaryNid(ec), eo, CONTENTS_MODES[mode], CHANGE_STEPS);
  // (…none where it threw, its exception the page's)
  if (made === undefined) return null;
  engineWritten();   // (…a cloned shadow tree's slots signaled: `cloneNode`'s)
  const copiesAt = finishChanges(made, 3);
  for (let i = copiesAt; i < made.length; i += 3) {
    bindingsCloningSteps(made[i], made[i + 1], made[i + 2]);
    if (isHtml(made[i + 1], 'select')) finalizeSelectOptions(made[i + 1], FINALIZE_CLONED);
  }
  throwCloneException();
  const frag = made[0];
  upgradeCopies(made, copiesAt);
  if (mode !== 'clone') setRangePoint(range, RANGE_BOTH, made[1] ?? sc, made[1] === null ? so : made[2]);
  return frag;
}
export function deleteRangeContents (range) { processRangeContents(range, 'delete'); }
export function cloneRangeContents  (range) { return processRangeContents(range, 'clone'); }
export function extractRangeContents(range) { return processRangeContents(range, 'extract'); }
// A one-element list of StaticRanges snapshotting the current selection — the
// `getTargetRanges()` of a `beforeinput` for an editing action whose target IS
// the selection (insertText, formatBold, and the like; deletion instead targets
// the range it will remove). Empty when there is no selection. Shared by the
// engine send_keys path and the testdriver Actions path so both report the same
// ranges.
hostSteps.targetRangesFromSelection = function (doc) {
  const r = realmHooks.selectionRange(doc);
  if (!r) return pageList();
  // (…each point at the Text node beside it, as real browsers report a target range: ranges.rs `rangeTextPoints`)
  const points = dom.rangeTextPoints(r);
  if (!points) return pageList();
  const startContainer = points[0], startOffset = points[1], endContainer = points[2], endOffset = points[3];
  return [new StaticRange({ startContainer, startOffset, endContainer, endOffset })];
};

// …and of a deletion the user's key makes in an editing host: the range it removes from the selection — its range, or the
// caret's to where a step back or `forward`, of a character or a `word`, takes it — each point at the Text node beside it
// (editing_delete.rs `deletionRange`), or where the caret is where it removes nothing (Chrome, Firefox).
export function deletionTargetRanges(forward, word, doc = globalThis.document) {
  const ends = selectionEnds(doc);
  const points = ends && dom.deletionRange(ends[0], ends[1], ends[2], ends[3], forward, word);
  if (!points) return hostSteps.targetRangesFromSelection(doc);
  return [new StaticRange({ startContainer: points[0], startOffset: points[1], endContainer: points[2], endOffset: points[3] })];
}

// XML serialization (DOM Parsing §3.2) is the arena's (serialize.rs): `XMLSerializer.serializeToString(node)` (dom-parser.js), and
// `innerHTML` / `outerHTML` in an XML document — those requiring the node well-formed, an InvalidStateError where it
// has no well-formed serialization.
export function xmlSerialize(node, inner, wellFormed) {
  const r = serializedXml(node, inner, wellFormed);
  if (typeof r !== 'string') throw new DOMException(r[0], 'InvalidStateError');
  return r;
}
function xmlSerializeInner(el) { return xmlSerialize(el, true, true); }
function xmlSerializeOuter(el) { return xmlSerialize(el, false, true); }

// `ParentNode.moveBefore(node, child)` (DOM "atomic move") — relocates `node` to
// be before `child` in this parent WITHOUT removing-and-reinserting, so the
// node's connectedness never changes and no connected/disconnected reactions
// fire. It is stricter than insertBefore: only an Element or CharacterData node
// can move, and `node` and this parent must share a shadow-including root.
// The ParentNode interfaces' (Element / Document / DocumentFragment), never Node's — `"moveBefore" in textNode` must
// be false. Its arguments converted: `node` a Node, `child` a Node or null ("to the end").
function parentNodeMoveBefore(parent, node, child) {
  // The move, the engine's (mutation.rs `moveChild`): the checks of "move" (https://dom.spec.whatwg.org/#move) — one
  // shadow-including tree, no ancestor of the parent, a reference child of it, an Element or CharacterData node, and a
  // Document's one element — then the node's edges, with the live ranges' and NodeIterators' steps a removal and an
  // insertion run (dom/nodes/moveBefore/moveBefore-nodeiterator.html, live-range-updates.html) — it stays connected:
  // none of these removing or insertion steps, but the engine's radio group and registry ones — recorded as a removal and
  // an insertion, and the moving steps: a parser-given form owner left in another tree, and the focus or hover moved with
  // it (the chains above it flip).
  dom.checkMove(node, parent, child);
  const oldParent = moveChildOf(parent, node, child);
  engineWritten();
  updatePictureImages();
  // The selects at both ends reconciled — a single select keeps only the last selected option, which a move in or around
  // can change — their `<selectedcontent>` following at the next microtask, a `<selectedcontent>` moved into one among
  // them (selected_content.rs `selectMoved`).
  selectReconciled(selectMovedOf(node, oldParent));
  // Connectedness is unchanged (same shadow-including root). A connected move
  // still runs custom-element reactions per moved element — connectedMoveCallback,
  // or the legacy disconnected/connected pair — with isConnected staying true.
  // (…a form-associated one's form owner and disabled state after them, each once and as it is now: HTML since
  // whatwg/html#13242, where Chrome 159 and Firefox 162 tell of what the move left first)
  if (isConnected(node)) fireCEMoveReactions(node);
  resetFormStateIn(node);
  if (oldParent !== null) legendsChanged(oldParent, [node]);
  if (oldParent !== parent) legendsChanged(parent, [node]);
  return undefined;
}

// The node that stands for `node` in tree order: itself, or an Attr's element (null for none).
function positionNode(node) {
  if (nodeTypeOf(node) !== NODE_ATTRIBUTE) return nidOf(node);
  const el = attrOwnerOf(node);
  return el ? nidOf(el) : null;
}
// An Attr's store key in its element; null for any other node, or an Attr with no element.
function positionAttrKey(node) {
  return nodeTypeOf(node) === NODE_ATTRIBUTE ? attrStoreKeyOf(node) : null;
}

// The HTML parser is html5ever, run natively (html_parse.rs); html-tree-builder.js takes the tree it builds onto our
// node ctors. `parseHtmlIntoLive` is the document load path (parse directly into the live document, reusing its
// skeleton); `parseHtmlInto` is the one-shot fresh-document path (DOMParser, frame fallback);
// `parseHtmlFragment` backs `parseFragment` (innerHTML / outerHTML / insertAdjacentHTML / createContextualFragment),
// context-aware. html-serialize.js keeps only the serializers.
const {
  builtSteps, parseHtmlIntoLive, parseXmlIntoLive, parseHtmlFragment, parseHtmlInto, writeAtScript, writeScriptCreated, closeScriptCreated, resumeScriptCreated,
  streamFragment, writeFragment, closeFragment, abortFragment, resumeFragment
} = installHtmlTreeBuilder({
  subtreeRemoved,
  syncInlineEventHandler, constructParsedCustomElement, appendedAttributeSteps,
  parserInsertionSteps
});
const { parseXmlInto, parseXmlFragment: buildXmlFragment } = installXmlParser({ builtSteps });
const streamInto = NATIVE_REALM.streamInto = installHtmlStreams({ streamFragment, writeFragment, closeFragment, abortFragment });
// `parseFragment(input, contextEl, declarative, registryOf)` — HTML fragment parsing in the context element's insertion mode (table / select /
// raw-text / foreign content, …), its elements of `registryOf`'s registry (the context's, a shadow root's for its host's
// context), its image elements updated as their adoption into the context's document has them (html_parse.rs
// `Build::images`). Callers thread the spec fragment context.
const parseFragment = parseHtmlFragment;

// In an XML/XHTML document, `innerHTML` / `outerHTML` setting and
// `insertAdjacentHTML` parse markup with the XML fragment parsing algorithm (in
// `context`'s namespace scope) rather than the HTML parser. A not-well-formed
// fragment is a SyntaxError DOMException (and nothing is inserted), per spec.
function parseXmlFragment(html, context, registryOf = context) {
  const nodes = buildXmlFragment(html, context);
  if (nodes === null) {
    throw new DOMException("The given markup is invalid XML, and therefore cannot be inserted into an XML document.", 'SyntaxError');
  }
  // Fragment-parsed elements inherit the CONTEXT's registry association (the
  // HTML path does this in the tree builder via curRegistry) — a scoped or
  // sticky-null context marks its parsed children.
  const ctxReg = registryOf && ceRegistryOf(registryOf);
  if (ctxReg !== undefined) for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    restampRegistries(n, REGISTRY_UNSET, ctxReg, true);
  }
  return nodes;
}

export {
  Node,
  Text,
  Comment,
  Element,
  DocumentFragment,
  ShadowRoot,
  Document,
  parseHtmlInto,
  parseHtmlIntoLive,
  parseXmlIntoLive,
  writeScriptCreated,
  closeScriptCreated,
  resumeScriptCreated,
  resumeFragment,
  parseXmlInto
};

// The object of a node the engine made (node_handle.rs `object_of`), of its interface: an element as
// `createElementNode` makes one, character data (a processing instruction's target its local name) and a fragment as
// their constructors do — each bound to the node's slot as it is made
// (`makingObjectOf`), none of its own made. Undefined for a kind the engine makes none of.
function engineNodeObject(nid, nodeType, localName, ns, prefix) {
  makingObjectOf(nid);
  try {
    switch (nodeType) {
      case NODE_ELEMENT: return createElementNode(localName, ns === '' ? null : ns, localName, prefix);
      case NODE_TEXT: case NODE_CDATA: case NODE_COMMENT: case NODE_FRAGMENT: return nodeOfType(nodeType);
      case NODE_PI: return piNode(ProcessingInstruction, localName);
      case NODE_DOCTYPE: return doctypeNode();
      default: return undefined;
    }
  } finally {
    makingObjectOf(-1);
  }
}
NATIVE_REALM.nodeObject = engineNodeObject;
// …and what another realm's code asks this one to make for a node this realm's code made (`makingRealmOf`).
Object.assign(NATIVE_REALM, {
  nodeOfType, attributeNode, doctypeNode, shadowRootNode, xmlDocumentNode, htmlDocumentNode, legacyEvent,
  clientRect: (x, y, width, height) => new DOMRect(x, y, width, height),
  clientRects: (rects) => rectList(listMap(rects, (r) => new DOMRect(r.x, r.y, r.width, r.height))),
  rangeOf: (doc) => newRange(doc),
  nodeIterator: (root, whatToShow, filter) => NodeIteratorBinding.create(root, whatToShow, filter),
  treeWalker: (root, whatToShow, filter) => TreeWalkerBinding.create(root, whatToShow, filter),
  processingInstructionNode: (target, data, doc) => piNode(ProcessingInstruction, target, data, doc),
  cloneNode, importNode, createElementIn, clickElement, beginFrameNavigation, setInnerHTML, insertMarkup, setOuterHTML, insertAdjacentHTML,
  createContextualFragment
});

// The document a window keeps loading the next one of its origin into (v8_runtime.rb `reuse_window_realm`) left as a
// new Document is: the listeners and handlers on it and its nodes erased, what the engine holds of it renewed
// (document_lifecycle.rs `renewDocument`), its adopted sheets, its fonts and its selection's range none, its sockets and
// event sources closed, as HTML's unloading document cleanup steps have it — what a new Document object would not have
// of the old (its expandos, and its skeleton elements' — the parse keeps them — stay: the gap CLAUDE.md lists).
hostSteps.renewDocument = function () {
  const doc = globalThis.document;
  for (let i = 0, list = dom.listenedIn(nidOf(doc)); i < list.length; i++) {
    const node = list[i];
    if (node) eraseListenersAndHandlers(node);
  }
  dom.renewDocument(nidOf(doc));
  adoptedSheetSteps.truncate(doc, 0);
  realmHooks.clearDocumentFonts(doc);
  realmHooks.collapseSelection(null, 0);
  realmHooks.renewLocation();
  realmHooks.renewNavigation();
  realmHooks.dropScripts();
  realmHooks.dropWebSockets?.();
  realmHooks.dropEventSources?.();
  realmHooks.dropLongPolls?.();
};
