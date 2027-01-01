// The streams HTML is written to (HTML "stream HTML"): what `streamHTML()` and the other streaming methods return, a
// WritableStream of the realm the method's node is of, whose chunks a fragment parser of their own (html-tree-builder.js
// `streamFragment`), in the realm of the document they go into, parses there as they come.
import { DOMException } from './dom-exception.js';
import { listFrom, realmHooks } from './engine.js';
import { InternalSet } from './intrinsics.js';
import { REALM, documentRealmOf, nodeDocumentOf, parentNodeOf } from './native-query-shadow.js';
import { NO_MEMBERS, WritableStream, writableError } from './streams.js';
import { IntrinsicPromise, toDOMString } from './webidl.js';

export function installHtmlStreams({ streamFragment, writeFragment, closeFragment, abortFragment }) {
  // The realm's document's "active streaming HTML parsers": each one's "document destroyed steps".
  const active = new InternalSet();
  realmHooks.endHtmlStreams = () => {
    for (let i = 0, ending = listFrom(active); i < ending.length; i++) ending[i]();
  };

  // The parser of a stream into `target`, of this realm's arena, before its child `before` (null: last), in the context of
  // `context` as `input` (sanitizer.js `parserInput`) says: its input written and ended, and its abort. `steps` what the stream
  // hears of it: `streamFragment`'s, and `destroyed`, as its document is.
  REALM.openStreamParser = (target, before, context, { sanitizer, runScripts }, { ended, displaced, destroyed }) => {
    const parser = streamFragment(target, before, context, sanitizer, runScripts, realmHooks.fragmentHooks, {
      displaced,
      ended() {
        active.delete(destroyed);
        ended();
      }
    });
    if (nodeDocumentOf(context) === globalThis.document) active.add(destroyed);
    return {
      __proto__: null,
      write: (text) => writeFragment(parser, text),
      close: () => closeFragment(parser),
      abort() {
        active.delete(destroyed);
        abortFragment(parser);
      }
    };
  };

  return function streamInto(target, before, context, input) {
    let controller, error = null, closing = null;
    const closed = (settle) => {
      if (closing !== null) settle(closing);
      closing = null;
    };
    const fail = (message, name) => {
      if (error !== null) return;
      error = new DOMException(message, name);
      writableError(controller, error);
      closed(({ reject }) => reject(error));
      parser.abort();
    };
    const displaced = () => fail('The node this stream inserts before is no longer a child of its target.', 'HierarchyRequestError');
    const parser = (documentRealmOf(context) ?? REALM).openStreamParser(target, before, context, input, {
      __proto__: null,
      ended: () => closed(({ resolve }) => resolve()),
      displaced,
      destroyed: () => fail('The document this stream parses into has been destroyed.', 'InvalidStateError')
    });
    return new WritableStream({
      __proto__: null,
      start(c) { controller = c; },
      write(chunk) {
        let text;
        try { text = toDOMString(chunk); } catch (e) {
          parser.abort();
          throw e;
        }
        // (…asked before the parser runs, which finds it so only where it has something to put there)
        if (before !== null && parentNodeOf(before) !== target) displaced();
        if (error === null) parser.write(text);
        if (error !== null) throw error;
      },
      close() {
        return new IntrinsicPromise((resolve, reject) => {
          closing = { __proto__: null, resolve, reject };
          parser.close();
        });
      },
      abort: () => parser.abort()
    }, NO_MEMBERS);
  };
}
