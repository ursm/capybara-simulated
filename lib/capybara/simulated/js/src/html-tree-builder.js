// The HTML parser's tree. The parser is html5ever, run natively (ext/csim_native/src/html_parse.rs), and the engine
// BUILDS what it parses into the arena itself — every parse, a page load's batch by batch between the scripts it stops
// for, a fragment's and a whole document's at once. What is left here is the page's side of it: the steps of the
// bindings' own for the elements a build names (`builtSteps`), the scripts a page load runs where the parser stops, the
// insertion point `document.write` writes at, and the hooks a build pauses for.
//
// Entry points:
//   - `parseHtmlInto(doc, html)` — one-shot, into a fresh document: DOMParser's and other standalone parses.
//   - `parseHtmlFragment(input, contextEl)` — `innerHTML` and the like, in the context element's own context.
//   - `parseHtmlIntoLive(liveDoc, html)` — parse directly into the LIVE `globalThis.document`, REUSING its `document` /
//     `<html>` / `<head>` / `<body>` identities (libraries capture `document.documentElement` etc. at load and reuse
//     them — replacing the skeleton strands those references). This is the document load path: the parse stops at
//     each `</script>` the page runs before it goes on, and `document.write` parses at the insertion point.
//   - `parseXmlIntoLive(liveDoc, xml)` — an XML document's load, its tree built by the XML rules (xml_parse.rs).
//   - `writeAtScript` — `document.write` at the insertion point of a script the parser is running.
//   - `writeScriptCreated` / `closeScriptCreated` / `resumeScriptCreated` — a script-created parser's (`document.open`,
//     which the engine makes: document_lifecycle.rs `docOpen`).
//   - `streamFragment` / `writeFragment` / `closeFragment` / `abortFragment` — a streamed fragment's (html-streams.js).

import { finalizeSelectOptions, FINALIZE_PARSED, hasAnyCEDefinitions, registryCodeOf, ceRegistryOf, isCustom } from './custom-elements.js';
import { isHtml } from './constants.js';
import { flushMutationDelivery, hasObservers, queueMutationObserverMicrotask } from './mutation-observer.js';
import { syncTargetFragment } from './target.js';
import { clearEdges } from './tree.js';
import { ceEnter, ceLeave, scriptOnStack } from './webidl.js';
import { rareDataOf, nodeDocumentOf, parentNodeOf, setNodeDocumentOf, childNodesOf } from './native-query-shadow.js';
import { documentElementOf } from './document-tree.js';
import { attrsOf, nidOf, nodeTypeOf } from './node-identity.js';
import { IMAGE_MADE, IMAGE_PARSED, IMAGE_STABLE, adoptIntoParent, bindAttribute, childPatched, loadImageResource, removeChild } from './dom-nodes.js';
import { isInertTemplateDocument, markupInsertionCounterOf, setMarkupInsertionCounter } from './document-state.js';
import { dom, hostSteps, listFind, listSlice, newList, pageList } from './engine.js';
import { stringIsWellFormed } from './intrinsics.js';
import { markupOf } from './sanitizer.js';
import {
  PARSER_NESTED, PARSER_BLOCKED, PARSER_ENDED, CE_DEFINED, OBSERVED, IN_BROWSING_CONTEXT, CUSTOM_ELEMENT_INSERTED,
  SELECT_NODE_INSERTED, SELECT_NODE_POPPED, CONNECT_INSERTED, MALFORMED, TEMPLATE_FOR_MADE, SCRIPT_PATCHED, DISPLACED, SUBTREE_MOVED, PENDING_NONE, PENDING_RUN,
  PENDING_DROP, PENDING_QUEUE, PENDING_QUEUE_AGAIN, BUILT_SELECT, BUILT_INSERTED, BUILT_CLOSED, BUILT_IMAGE, BUILT_PATCHED, RESUME_GONE, RESUME_GO
} from './generated/engine/html_parse.js';

export function installHtmlTreeBuilder({
  subtreeRemoved,
  syncInlineEventHandler, constructParsedCustomElement, appendedAttributeSteps,
  parserInsertionSteps
}) {
  // A parse that goes on past a call (`parseOf`): its id in html_parse.rs and its document — the engine keeps how many
  // scripts it is running, its pending parsing-blocking script and whether it is paused for it (`parserState`,
  // `htmlPendingNext`), and that it is its document's active parser (`docParser`) — and:
  //   live   — the reused skeleton nodes plus per-tag "already taken" flags.
  //   stream — the page's hooks (`parseHtmlIntoLive(doc, html, streamHooks)`): what a build leaves the page — its
  //            elements connected and upgraded incrementally, a customizable select mirrored, each parser-blocking
  //            <script> run at its `</script>`. Null for a document with no browsing context.
  //   loads  — whether it is a page load's.
  const NO_OPTIONS = { __proto__: null, sanitizer: undefined, runScripts: false };
  // (…the skeleton of a parse that reuses none)
  const NO_SKELETON = { html: null, head: null, body: null, usedHtml: true, usedHead: true, usedBody: true };
  const parseOf = (id, doc, live, stream, loads) => ({ id, doc, live, stream, loads, stepped: null, connected: null, fragment: null });
  // The one in progress of a document's active parser, which `document.write` writes to: saved and restored around every
  // such parse, a parse-time script starting another (`document.open`).
  let cur = null;

  // Whether `node` is in template contents — its node document an inert template document (documents.rs).
  function inTemplateContents(node) {
    const od = nodeDocumentOf(node);
    return !!od && isInertTemplateDocument(od);
  }

  // (…a reused element's cached Attr nodes dropped, which snapshot its previous attributes)
  function dropAttrNodes(el) {
    const rare = rareDataOf(el);
    if (rare !== undefined) rare.attrNodes = undefined;
  }

  // A parsed image element — the engine's to tell (image_requests.rs `is_image_element`): an <img>, an SVG <image>, a
  // <video poster> — in the LIVE document starts fetching + decoding as soon as it is INSERTED, so naturalWidth/complete
  // and the load event are populated for later script. Run on insertion, not creation: an <img> in a
  // <picture> resolves its parent's matching <source> ("update the image data"), which needs the
  // picture parent and the <source> siblings that only exist once the element is in the tree. Gated
  // on `loadParsedImage`'s parses: a DOMParser document, an innerHTML/<template> fragment, and other non-browsing-context
  // parses are inert per spec (they load no resources), and "update the image data" makes no second request for the
  // URL its current one is coming from (image_requests.rs `stable_state`), which keeps a re-append from re-fetching.
  // (…an image in template contents none: its node document, the inert template document, is not fully active)
  // (…its stable state, which "update the image data" awaits, come by the time a script runs next (HTML: the parser
  // performs a microtask checkpoint before it does) — but for one a running script's `document.write` inserted, or a
  // streamed fragment's, whose writer may be one)
  function loadParsedImage(p, node) {
    if (nodeDocumentOf(node) === p.doc) {
      loadImageResource(node, IMAGE_PARSED | (p.fragment === null && (parserState(p) & PARSER_NESTED) === 0 ? IMAGE_STABLE : 0));
    }
  }

  // The document's children taken out, the removing steps of each run — but for `kept`'s, which goes back in.
  function emptyDocument(doc, kept = null) {
    for (let i = 0, list = clearEdges(doc); i < list.length; i++) { const c = list[i]; if (c !== kept) subtreeRemoved(c); }
  }

  // Detach the live document's current tree in preparation for a fresh parse,
  // preserving the document / <html> / <head> / <body> element identities:
  //   - Detach the prolog (doctype / comments before <html>), its removing steps run.
  //   - Detach <html> from the document (the parser re-appends it, so the prolog
  //     it emits first lands in the correct order — before <html>).
  //   - Detach <html>'s children, <head> / <body> included (the parser re-appends
  //     them where the new markup puts them).
  //   - Empty <head> / <body> (their subtrees' removing steps run).
  // Their attributes are reset by the build when the parser reuses them (html_parse.rs `Build::reset`).
  function resetLiveDocument(liveDoc, liveHtml, liveHead, liveBody) {
    emptyDocument(liveDoc, liveHtml);
    // …and the root's own children, the reused `<head>` / `<body>` included: they go back in where the parser puts them.
    // Left in place, a head script saw a connected `<body>` (Chrome and Firefox: `document.body` is null until the
    // parser reaches it) and the root's other children landed after both (`<html><!--c--><head>` read HEAD, BODY,
    // #comment where the tree is #comment, HEAD, #text, BODY).
    if (liveHtml) {
      for (let i = 0, list = clearEdges(liveHtml); i < list.length; i++) {
        const c = list[i];
        if (c !== liveHead && c !== liveBody) subtreeRemoved(c);
      }
    }
    if (liveHead) {
      for (let i = 0, list = clearEdges(liveHead); i < list.length; i++) { const c = list[i]; subtreeRemoved(c); }
    }
    if (liveBody) {
      for (let i = 0, list = clearEdges(liveBody); i < list.length; i++) { const c = list[i]; subtreeRemoved(c); }
    }
  }

  // Start a parse of `html` (html_parse.rs `htmlParse`) whose document is `doc` — its active parser — its batches built
  // as `nextBatch` asks for them (an iframe srcdoc document, which HTML parses in no-quirks mode whatever its doctype,
  // the engine tells by `doc`'s URL); a text document's with `plaintext`, its text the content of a `<pre>` (HTML "load
  // a text document").
  function startParse(doc, html, plaintext) {
    const text = String(html == null ? '' : html);
    return dom.htmlParse(text, stringIsWellFormed(text), nidOf(doc), plaintext)[0];
  }
  // Whether a parse has a script running with an insertion point — its script nesting level above zero — a pending
  // parsing-blocking script waiting, and its input run out at its end: the engine's (html_parse.rs `htmlParserState`).
  const parserState = (p) => dom.htmlParserState(p.id);
  // The node a parse's handle names — the script it stopped for.
  const handleOf = (p, k) => dom.htmlHandle(p.id, k);

  // Run the parse on: each script it stops for prepared, run where it is ready, then it goes on — to the end of its
  // input, or to where it pauses for a pending parsing-blocking script it cannot wait on here (`runPending`).
  function runParse(p) {
    while (runPending(p)) {
      const status = nextBatch(p);
      if (status < 0) return;
      scriptClosed(p, handleOf(p, status));
    }
  }
  // The parse run on to where it stops — a script to run first (its handle), or the input run out (-1) — and the batch
  // it took to get there built by the engine (html_parse.rs `htmlRunBuilt`: none of the page's code runs as its nodes
  // are made and inserted, but for the constructors of the custom elements it makes, and no steps of the bindings' own
  // with them, but those `takeBuilt` runs after it). A build PAUSES where the page acts before it goes on: after a
  // custom element it constructed went in — it, and what came before it, connected as they stand, its connectedCallback
  // before the next start tag's constructor, as the parser's insertion of it pops the element queue it pushed — and at a
  // customizable select's node, inserted or closed, which the page mirrors into its `<selectedcontent>` as the parser
  // goes (`stream.onSelectNode`) — and where an XML document turns out not well-formed, whose tree so far, connected, is
  // taken out for the `<parsererror>` that follows.
  // (…no further than what aborted it — HTML "abort a parser": "Throw away any pending content in the input stream, and
  // discard any future content" — a script, a constructor, a frame's load fired at once: as the input run out, no script
  // run of what it had got to)
  // (…a document with no browsing context — a script-created parser's in `createHTMLDocument`'s — has no stream: no
  // constructor runs and no connection step, and its selects' options are set up as they close, as a fragment's are)
  // (…whether a constructor the build runs is cleaned up after with a microtask checkpoint — no script beneath the
  // parser — asked at the first one (`stream.callbackCleanUpDue`) and kept until the parse stops for a script or its
  // input: none of what runs between its batches — a connectedCallback, a frame's load — leaves a script beneath it.
  // A build pauses after each custom element, so asked per batch it was asked per element.)
  let constructorCheckpoint;
  function nextBatch(p) {
    const outer = constructorCheckpoint;
    constructorCheckpoint = undefined;
    try {
      while (!parserAborted(p)) {
        const status = buildOn(p);
        if (status !== PAUSED) return parserAborted(p) ? -1 : status;
      }
      return -1;
    } finally {
      constructorCheckpoint = outer;
    }
  }
  // …a build of it, and what the page does where that pauses: then `PAUSED`, else the status it stopped with.
  const PAUSED = null;
  function buildOn(p) {
    const stream = p.stream, status = runBatch(p);
    switch (status) {
      case CUSTOM_ELEMENT_INSERTED: stream.onCustomElementInserted(constructorCheckpoint === true); break;
      case CONNECT_INSERTED: stream.onConnectDue(); break;
      case MALFORMED:
        stream.onWritten();
        emptyDocument(p.doc);
        break;
      case SCRIPT_PATCHED: stream.onScriptPatched(p.stepped); break;
      case TEMPLATE_FOR_MADE: break;
      // (…their callbacks cleaned up after as a custom element's that goes in are)
      case SUBTREE_MOVED:
        for (let i = 0; i < p.connected.length; i++) connectSubtree(stream, p.connected[i]);
        if (p.fragment === null && (constructorCheckpoint ??= stream.callbackCleanUpDue())) stream.checkpoint();
        break;
      case DISPLACED: p.fragment.displaced(); break;
      case SELECT_NODE_INSERTED:
      case SELECT_NODE_POPPED: stream.onSelectNode(p.stepped, status === SELECT_NODE_POPPED); break;
      default: return status;
    }
    return PAUSED;
  }
  function connectSubtree(stream, el) {
    const ce = ceEnter();
    try { stream.onSubtreeConnected(el); } finally { ceLeave(ce); }
  }
  const parserAborted = (p) => (p.fragment !== null ? p.fragment.aborted : dom.docParserAborted(nidOf(p.doc)));
  function runBatch(p) {
    const { live, stream } = p;
    // (…what a stream builds of its target's document, which a script may move to another)
    if (p.fragment !== null) p.doc = nodeDocumentOf(p.fragment.target);
    const flags = (stream ? (hasAnyCEDefinitions() ? CE_DEFINED : 0) | IN_BROWSING_CONTEXT : 0) | (hasObservers() ? OBSERVED : 0);
    // (…the custom elements it moved told of it as it ends, which it does with each move: HTML "insert an element at the
    // adjusted insertion location", an element queue pushed around it)
    const ce = ceEnter();
    let made, connects;
    try {
      made = dom.htmlRunBuilt(p.id, flags, p.doc, live.usedHtml ? null : live.html, live.usedHead ? null : live.head, live.usedBody ? null : live.body);
      // (…none where the engine failed partway — a node factory's exception what the page sees — or a panic wound the
      // parse down, and it goes no further)
      if (made === undefined || made.length === 1) return -1;
      connects = takeBuilt(p, made);
    } finally {
      ceLeave(ce);
    }
    if (p.fragment !== null) stream.onBuilt(p.fragment.target, connects);
    return made[0];
  }
  // A batch the engine built (`htmlRunBuilt`'s answer): the document's mode it set; the skeleton elements it reused —
  // their bindings' state of their old attributes dropped — then the steps of the bindings' own for the elements it
  // names (`builtSteps`); and what the page's insertions feed the stream: the elements with a connection step, a style
  // sheet coming in; then the images that fetch on insertion; and the node it paused at, the last it names. Those
  // elements with a connection step.
  function takeBuilt(p, made) {
    const { live, stream } = p;
    const sheets = made[1], connect = made[2], images = made[3], reused = made[4], count = made[5];
    const at = 6, imagesAt = at + connect, reusedAt = imagesAt + images, end = reusedAt + reused;
    for (let k = reusedAt; k < end; k++) {
      const el = made[k];
      dropAttrNodes(el);
      if (el === live.html) live.usedHtml = true;
      else if (el === live.head) live.usedHead = true;
      else if (el === live.body) live.usedBody = true;
    }
    p.stepped = count > 0 ? made[at + count - 1] : null;
    if (made[0] === SUBTREE_MOVED) p.connected = listSlice(made, end, at + count);
    builtSteps(made, at + count);
    const connects = listSlice(made, at, imagesAt);
    if (stream && p.fragment === null) stream.onBuilt(p.id, connects, sheets !== 0);
    // (…each image fetched under the referrer policy its document had as the batch inserted it: html_parse.rs noted it)
    for (let k = imagesAt; k < reusedAt; k++) loadParsedImage(p, made[k]);
    return connects;
  }
  // The parser stopped at `el`'s `</script>`: the script prepared (HTML "An end tag whose tag name is 'script'" in the
  // text insertion mode) with an INSERTION POINT (§8.4.3) just past its end tag, the script nesting level one more
  // while it is (the engine's, html_parse.rs `htmlScriptBegin`) — and run where it stands where it is ready, an inline
  // one no style sheet blocks; one that is not is the parse's pending parsing-blocking script (`htmlScriptEnd`), which
  // `runPending` takes. A parse into a document with no browsing context runs none, nor is a script in template contents
  // ever prepared (inert).
  // A parser-blocking script runs AFTER its end tag is processed (HTML's "text" insertion mode pops the `<script>`
  // and restores the insertion mode first), which the parser has done by the time it stops.
  // (…a streamed fragment's as its method was told to run them: one in no document, or in template contents, is left to
  // the insertion that puts it in one)
  function scriptClosed(p, el) {
    const stream = p.stream;
    if (p.fragment !== null ? !p.fragment.runScripts : !stream || inTemplateContents(el)) return;
    stream.onScriptEnd(el);
    if (parserAborted(p)) return;
    let prepared = 0, ready = false;
    dom.htmlScriptBegin(p.id);
    try { prepared = stream.onScript(el, p) || 0; } finally { ready = dom.htmlScriptEnd(p.id, prepared); }
    if (ready) runPrepared(p, prepared);
  }
  // The pending parsing-blocking script, where the parse has one, run before anything after it is tokenized — whether
  // the parser goes on (html_parse.rs `pending_next`): it runs once the script nesting level is back to zero — a page
  // load's parser spinning the event loop until it is ready; a script-created one stays paused instead, the `write`
  // that reached it returning to its caller, and goes on from a task once the script is ready (`stream.onPaused`,
  // `resumeScriptCreated`). One whose parser was aborted meanwhile is let go of.
  // (…a streamed fragment's goes on from a task whoever its writer is: "Queuing a task avoids spinning the event loop
  // while script might be on the call stack", HTML)
  function runPending(p) {
    const stream = p.stream;
    while (parserState(p) & PARSER_BLOCKED) {
      const resumed = p.fragment === null || p.fragment.resumed;
      if (p.fragment !== null) p.fragment.resumed = false;
      const next = dom.htmlPendingNext(p.id, !resumed || scriptOnStack()), what = next[0], prepared = next[1];
      switch (what) {
        case PENDING_NONE: return true;
        case PENDING_RUN: runPrepared(p, prepared); break;
        case PENDING_DROP: stream.releaseScript(prepared); return true;
        case PENDING_QUEUE: stream.onPaused(p, prepared, false); return false;
        case PENDING_QUEUE_AGAIN: stream.onPaused(p, prepared, true); return false;
        default: return false;
      }
    }
    return true;
  }
  // …a script prepared, waited on and run: the script nesting level back at zero, the insertion point undefined, as the
  // parser waits on its fetch, or on a style sheet that blocks it (HTML "spin the event loop": a `document.write` of a
  // task that runs meanwhile opens the document, which aborts the parser), and one more as it runs, its insertion point
  // just before the next input character — the same place as past its end tag by the time it runs. The pending one is
  // the parse's until then (`htmlScriptBegin`), a task's `write` as the parser waits only inserting; or until it is
  // let go of unrun (`htmlPendingOver`).
  // (…let go of however its wait and its run end: `stream.releaseScript`)
  function runPrepared(p, prepared) {
    const stream = p.stream;
    let began = false;
    try {
      if (!stream.waitScript(prepared) || parserAborted(p)) return;
      dom.htmlScriptBegin(p.id, prepared);
      began = true;
      try { stream.runScript(prepared); } finally { dom.htmlScriptEnd(p.id, 0); }
    } finally {
      if (!began) dom.htmlPendingOver(p.id, prepared);
      stream.releaseScript(prepared);
    }
  }

  // `document.write` from a script the parser is running: its markup goes into the input stream at the insertion
  // point and is tokenized THERE, before `write` returns, up to the insertion point. Appended to `<body>` instead,
  // `<div>one<script>document.write("two")</script> four</div>` read "one four two" (Chrome and Firefox: "one two
  // four"). A `<script>` in the written markup runs right there, inside `write`, with an insertion point of its own —
  // unless it is an EXTERNAL one: that is the pending parsing-blocking script, it runs once the writer (and every script
  // it is nested in) has returned, and until it has, a further `write` only inserts (nothing is tokenized past a pending
  // script). (An inline one runs there even where a style sheet blocks scripts: html_parse.rs `htmlScriptEnd`.) What it inserted is connected before `write` returns, as the parser's insertion
  // of each runs its post-connection steps (a written `<meta name=referrer>` sets the policy a fetch after it is sent
  // under, a written `<select>` selects its first option: Chrome).
  // (…the parse running that script `cur`: the document's active parser — the engine's to say it is running one: document_lifecycle.rs `docMarkupSteps`. Another realm's `write`
  // called on the document runs the document's own realm's steps, this module's of it; nothing is written where no
  // parse of it is this module's after all.)
  function writeAtScript(doc, html) {
    const p = cur, text = String(html);
    if (p === null || p.doc !== doc) return;
    if (dom.htmlWrite(p.id, text, stringIsWellFormed(text)) !== true || parserState(p) & PARSER_BLOCKED) return;
    runParse(p);
    p.stream.onWritten();
  }
  // Run the parse `p` of its document's active parser on, that the one in progress meanwhile.
  function runActive(p) {
    const outer = cur;
    cur = p;
    try { runParse(p); } finally { cur = outer; }
  }

  // `html` parsed at once into `doc`, a fresh document (documents.rs `documentToParse`), by the engine (html_parse.rs
  // `htmlParseDocument`). Scripting DISABLED: `<noscript>` content is parsed as elements
  // (DOMParser-parseFromString-html.html "noscript works"), and no script runs. With a `sanitizer` configuration
  // (sanitizer.js), what it keeps of the markup.
  function parseHtmlInto(doc, html, sanitizer) {
    const text = String(html == null ? '' : html);
    const made = dom.htmlParseDocument(text, stringIsWellFormed(text), doc, sanitizer);
    if (made !== undefined) builtSteps(made, 1);
  }

  // Parse the markup of `input` as an HTML fragment in `contextEl`'s context (the element whose innerHTML/insertAdjacentHTML/etc. is
  // being parsed), built by the engine (html_parse.rs `htmlParseFragment`): the fragment insertion mode for the context
  // (table / select / raw-text `<textarea>`/`<script>`/`<style>`, foreign content in an `<svg>`, an `<html>`'s "before
  // head", …), the form element pointer its nearest form, the mode of its document — a context that is no element (a
  // document, a fragment) parsing "in body". Returns an array of the parsed top-level nodes,
  // detached, for the caller to adopt, owned by `contextEl`'s document (or the main document), each element taking the
  // context's registry association (a shadow root's or an element's in a scoped tree). Its scripts are
  // already started — but with `input.runScripts` they run once they are inserted, as those `createElement` makes do
  // (sanitizer.js `parserInput`). With `declarative` (setHTMLUnsafe's), the declarative shadow roots the markup makes are
  // attached; with an `input.sanitizer` configuration, what it keeps of the markup made. Then the bindings' steps for the
  // elements the build names (`builtSteps`).
  // (…`registryOf` the node whose registry association its elements take: the context's, a shadow root's for its host's —
  // `inert` whether they are for template contents, whose document loads no image)
  function parseHtmlFragment(input, contextEl, declarative = false, registryOf = contextEl, inert = false) {
    const ownerDoc = contextEl ? nodeDocumentOf(contextEl) : globalThis.document;
    const registry = registryOf ? ceRegistryOf(registryOf) : undefined;
    const { sanitizer, runScripts } = typeof input === 'string' ? NO_OPTIONS : input, text = String(markupOf(input) ?? '');
    const made = dom.htmlParseFragment(text, stringIsWellFormed(text), contextEl ? nidOf(contextEl) : null, ownerDoc,
                                      declarative, registryCodeOf(registry), registry, sanitizer, runScripts);
    // (…none for a parse a panic wound down)
    if (made === undefined || made[0] < 0) return pageList();
    const count = made[0];
    builtSteps(made, 1 + count, inert);
    return listSlice(made, 1, 1 + count);
  }
  // …and the bindings' steps for the elements a build names, from `made[at]` on (html_parse.rs `Build::answer`): an
  // attribute's (an event handler, a named property, a details' `open`), an element's insertion steps, a select's
  // options set up, a details' closing where its name group has another open one, a fragment's image element's update.
  function builtSteps(made, at, inert = false) {
    for (let i = at; i < made.length; i += 3) {
      const el = made[i], names = made[i + 1], flags = made[i + 2];
      if (names) {
        for (let i = 0; i < names.length; i++) {
          const name = names[i];
          syncInlineEventHandler(el, name, attrsOf(el)[name], false, inert);
          appendedAttributeSteps(el, name, attrsOf(el)[name]);
        }
      }
      // (…a details' exclusivity the engine's: one it closed as it inserted it — its `open` removed then — has its toggle
      // queued from the open it was made with to closed)
      if (flags & BUILT_CLOSED) dom.queueToggleTask(el, true, false);
      if (flags & BUILT_INSERTED) parserInsertionSteps(el);
      if (flags & BUILT_SELECT) finalizeSelectOptions(el, FINALIZE_PARSED);
      if (flags & BUILT_PATCHED) childPatched(el);
      if (flags & BUILT_IMAGE && !inert) loadImageResource(el, IMAGE_MADE);
    }
  }
  // Parse `html` directly into the live document, reusing its skeleton. The caller owns everything after tree
  // construction: custom-element upgrades, cascade rebuild, and running the deferred scripts — "the end" of its parse,
  // where that parse is still the document's active parser as it is done: whether it is (none of an aborted one's,
  // which a `document.open()` from no script of its own replaced: the document written is that one's).
  function parseHtmlIntoLive(liveDoc, html, streamHooks, plaintext = false) {
    const liveHtml = documentElementOf(liveDoc) || null;
    const liveHead = liveHtml ? listFind(childNodesOf(liveHtml), (c) => isHtml(c, 'head')) : null;
    const liveBody = liveHtml ? listFind(childNodesOf(liveHtml), (c) => isHtml(c, 'body')) : null;
    syncTargetFragment();
    resetLiveDocument(liveDoc, liveHtml, liveHead, liveBody);
    const skeleton = { html: liveHtml, head: liveHead, body: liveBody, usedHtml: false, usedHead: false, usedBody: false };
    return parseIntoLive(liveDoc, skeleton, streamHooks, () => startParse(liveDoc, html, plaintext));
  }
  // …and an XML document's, by the XML rules (xml_parse.rs `xmlParse`): no skeleton — the document's tree is replaced
  // whole — its scripts run where an HTML document's do, at their end tags.
  function parseXmlIntoLive(liveDoc, xml, streamHooks) {
    syncTargetFragment();
    emptyDocument(liveDoc);
    return parseIntoLive(liveDoc, NO_SKELETON, streamHooks, () => dom.xmlParse(String(xml == null ? '' : xml), nidOf(liveDoc)));
  }
  function parseIntoLive(liveDoc, skeleton, streamHooks, start) {
    const p = parseOf(start(), liveDoc, skeleton, streamHooks || null, true);
    try {
      runActive(p);
      return dom.docParser(nidOf(liveDoc)) === p.id;
    } finally {
      dom.htmlDone(p.id);
    }
  }

  // A SCRIPT-CREATED parser (HTML "document open steps" 16-17, the engine's: html_parse.rs `begin_script_created`): a
  // parse of the document `open` emptied, from no input, its insertion point at the end of its input stream, which
  // `document.write` feeds and only `document.close` ends (`htmlClose`). `open` set the document's mode no-quirks, which
  // the parser sets again from the doctype written — or none, its input ended: quirks (WPT
  // opening-the-input-stream/quirks.window.js; Chrome and Firefox, a `createHTMLDocument`'s too) — but an iframe srcdoc
  // document's, which stays no-quirks. With `streamHooks` (the realm's own document, which has a browsing context) its
  // scripts run at their end tags, as a page load's do; without, none. It builds into no skeleton of the document's.
  // `html` inserted at its insertion point and parsed up to it — its scripts run as their end tags come — unless a
  // parsing-blocking script is pending (then it waits for that), or to where the parser pauses for one (`runPending`):
  // whether that ended the parse. (`id` the parse, the document's active parser the engine named:
  // document_lifecycle.rs `docMarkupSteps`)
  function writeScriptCreated(doc, id, html, streamHooks) {
    const p = parseOf(id, doc, NO_SKELETON, streamHooks, false), text = String(html);
    if (dom.htmlWrite(p.id, text, stringIsWellFormed(text)) !== true || parserState(p) & PARSER_BLOCKED) return false;
    return parseScriptCreated(p);
  }
  // …and its input stream ended (`document.close`, an explicit end inserted after what was written): parsed to its
  // end, the parse gone — true where it ended now. From a script it is running, or past a pending script, the parse
  // goes on with what it has first, and ends as the write that ran it is done.
  function closeScriptCreated(doc, id, streamHooks) {
    const p = parseOf(id, doc, NO_SKELETON, streamHooks, false);
    dom.htmlClose(p.id);
    if (parserState(p) !== 0) return false;
    return parseScriptCreated(p);
  }
  // …and the task a paused one goes on from (`stream.onPaused`), its pending parsing-blocking script `prepared`: run
  // where it is ready, with no script beneath it, then the parse on — or the next task queued where it is not yet
  // (`runPending`): true where that ended the parse, false where it has not, and undefined where the task has nothing
  // to go on with — the parse its document's no more (opened anew, gone: what was prepared let go of), or its pending
  // script another task's.
  function resumeScriptCreated(doc, id, prepared, streamHooks) {
    const found = dom.htmlResume(id, nidOf(doc), prepared);
    if (found === RESUME_GO) return parseScriptCreated(parseOf(id, doc, NO_SKELETON, streamHooks, false));
    if (found === RESUME_GONE) streamHooks.releaseScript(prepared);
    return undefined;
  }
  function parseScriptCreated(p) {
    runActive(p);
    const state = parserState(p);
    if (!(state & PARSER_ENDED) || state & PARSER_BLOCKED) return false;
    dom.htmlDone(p.id);
    return true;
  }

  // A STREAMED FRAGMENT's parser (HTML "stream HTML"; html_stream.rs): a script-created one of no document's active parser,
  // whose input the writes of its WritableStream are, parsed straight into `target` before its child `before` (null: last) in
  // the context of `context`, sanitized by the configuration `sanitizer` — undefined: none — its scripts run at their end
  // tags where `runScripts`. `steps` what its stream hears: its parser stopped at the end its `close` gave it (`ended`), or
  // found `before` in its target no more, with something to go there (`displaced`, which aborts it).
  function streamFragment(target, before, context, sanitizer, runScripts, streamHooks, steps) {
    const doc = nodeDocumentOf(context);
    const id = dom.htmlStream(nidOf(target), before === null ? null : nidOf(before), nidOf(context), doc, sanitizer, runScripts);
    const p = parseOf(id, doc, NO_SKELETON, streamHooks, false);
    p.fragment = { target, runScripts, ended: steps.ended, displaced: steps.displaced, running: false, resumed: false, closed: false, aborted: false, deferred: newList() };
    return p;
  }
  // "Run a fragment parser", of `text` more: as far as its input goes, or to a script it pauses for; from a script it runs,
  // none of it — the run that script is in takes what was written.
  function writeFragment(p, text) {
    if (p.fragment.aborted) return;
    dom.htmlWrite(p.id, text, stringIsWellFormed(text));
    runFragment(p);
  }
  function closeFragment(p) {
    p.fragment.closed = true;
    dom.htmlClose(p.id);
    runFragment(p);
  }
  function runFragment(p) {
    const f = p.fragment;
    if (f.running || f.aborted) return;
    f.running = true;
    try { runParse(p); } finally { f.running = false; }
    if (f.aborted) dropFragment(p);
    else if (f.closed && !(parserState(p) & PARSER_BLOCKED)) {
      dom.htmlDone(p.id);
      f.ended();
      if (f.deferred.length !== 0) p.stream.runDeferred(f.deferred);
    }
  }
  // "Abort a fragment parser": nothing more of its input parsed — once what runs in it returns, where something does — its
  // pending script let go of, and none of its deferred ones run.
  function abortFragment(p) {
    if (p.fragment.aborted) return;
    p.fragment.aborted = true;
    if (!p.fragment.running) dropFragment(p);
  }
  function dropFragment(p) {
    const prepared = dom.htmlStreamAborted(p.id);
    if (prepared !== 0) p.stream.releaseScript(prepared);
    // (…its open elements popped)
    while (buildOn(p) !== -1);
    dom.htmlDone(p.id);
    p.stream.dropDeferred(p.fragment.deferred);
  }
  // …and the task a paused one goes on from, its pending script `prepared`.
  function resumeFragment(p, prepared) {
    if (p.fragment.aborted || dom.htmlResume(p.id, nidOf(p.doc), prepared) !== RESUME_GO) return;
    p.fragment.resumed = true;
    runFragment(p);
  }

  // HTML "create an element for the token" where it will execute script, for a live batch the engine builds
  // (html_parse.rs `construct`): the constructor of the custom element's definition `def` run, a microtask checkpoint
  // before it and what it queued run as its construct callback is cleaned up after — ahead of what is checked of the
  // element it made — where no script runs beneath the parser (`constructorCheckpoint`, `stream.checkpoint`): the
  // element, of the node document of `parent`, its intended parent, and whether it is custom (a constructor that failed
  // leaves an HTMLUnknownElement) — …
  // (…the checkpoint notifies the records of what the batch inserted so far; a frame's document loaded at once under its
  // parent's script, where a browser loads it from a task, has those alone delivered, as before one of its scripts:
  // bridge.entry.js `onScript`)
  hostSteps.constructParsedElement = (def, parent, prefix) => {
    const doc = nodeDocumentOf(parent) || parent;
    return withMarkupInsertionRefused(doc, () => {
      const stream = cur.stream;
      const checkpoint = stream !== null && (constructorCheckpoint ??= stream.callbackCleanUpDue());
      if (checkpoint) {
        queueMutationObserverMicrotask();
        stream.checkpoint();
      } else if (cur.loads && !(parserState(cur) & PARSER_NESTED)) {
        flushMutationDelivery();
      }
      const el = constructParsedCustomElement(def, parent, doc, prefix, checkpoint ? stream.checkpoint : undefined);
      setNodeDocumentOf(el, doc);
      return [el, isCustom(el)];
    });
  };
  // …and the attributes of its token — `[namespace, prefix, localName, value, …]` — appended to a custom one, their
  // attributeChanged reactions run as it is made (an element queue pushed around them).
  hostSteps.appendParsedAttributes = (el, attributes) => {
    withMarkupInsertionRefused(nodeDocumentOf(el), () => {
      const ce = ceEnter();
      try {
        for (let i = 0; i < attributes.length; i += 4) bindAttribute(el, attributes[i], attributes[i + 1], attributes[i + 2], attributes[i + 3]);
      } finally {
        ceLeave(ce);
      }
    });
  };
  // What the adoption agency puts into `parent` from another document (html_parse.rs `adopted`).
  hostSteps.adoptParsed = adoptIntoParent;
  // What a `<template for>` replaces, `nodes`, removed (content_patching.rs `replace`) — each that still has a parent, which
  // the events the one before it fired may have changed.
  hostSteps.removeReplaced = (nodes) => {
    withMarkupInsertionRefused(nodeDocumentOf(nodes[0]), () => {
      for (let i = 0; i < nodes.length; i++) {
        const parent = parentNodeOf(nodes[i]);
        if (parent !== null) removeChild(parent, nodes[i]);
      }
    });
  };
  // `run` with the throw-on-dynamic-markup-insertion counters of `doc` — an element's node document as it is made, that of
  // what a patch replaces — and of the document parsed held — two, where a script moved its parent to another — until its
  // reactions have run: a `document.write` in one throws, as in Chrome and Firefox.
  function withMarkupInsertionRefused(doc, run) {
    const parsed = cur === null ? doc : cur.doc;
    const count = (d, by) => setMarkupInsertionCounter(d, (markupInsertionCounterOf(d) || 0) + by);
    count(doc, 1);
    if (parsed !== doc) count(parsed, 1);
    try {
      return run();
    } finally {
      count(doc, -1);
      if (parsed !== doc) count(parsed, -1);
    }
  }

  return {
    builtSteps, parseHtmlInto, parseHtmlFragment, parseHtmlIntoLive, parseXmlIntoLive, writeAtScript, writeScriptCreated, closeScriptCreated, resumeScriptCreated,
    streamFragment, writeFragment, closeFragment, abortFragment, resumeFragment
  };
}
