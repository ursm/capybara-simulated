// XPath (DOM § 8): xpath.rs evaluates XPath 1.0 over the arena; this is the binding — XPathEvaluator,
// XPathExpression and XPathResult, a resolver asked for the expression's prefixes as WebIDL calls a callback
// interface, and the answer mapped back onto the JS tree.

import { NODE_ATTRIBUTE } from './constants.js';
import { currentTreeGen } from './generations.js';
import {
  defineXPathEvaluator,
  defineXPathExpression,
  defineXPathResult
} from './generated/bindings.js';
import { PLATFORM, isCallable, slotsOf } from './webidl.js';
import { DOMException } from './dom-exception.js';
import { attrOwnerOf, attrStoreKeyOf, localNameOf, namespaceOf, nidOf, nodeTypeOf } from './node-identity.js';
import { nodeDocumentOf } from './native-query-shadow.js';
import { attrNodeFor, attrValueOf, nodeNameOf } from './dom-nodes.js';
import { dom, listBuild, listMap, realmHooks } from './engine.js';
import { reflectApply } from './intrinsics.js';
import {
  ANY_TYPE,
  ANY_UNORDERED_NODE_TYPE,
  BOOLEAN_TYPE,
  FIRST_ORDERED_NODE_TYPE,
  NUMBER_TYPE,
  ORDERED_NODE_ITERATOR_TYPE,
  ORDERED_NODE_SNAPSHOT_TYPE,
  STRING_TYPE,
  UNORDERED_NODE_ITERATOR_TYPE,
  UNORDERED_NODE_SNAPSHOT_TYPE
} from './generated/engine/xpath.js';

function isIterator(type) { return type === UNORDERED_NODE_ITERATOR_TYPE || type === ORDERED_NODE_ITERATOR_TYPE; }
function isSnapshot(type) { return type === UNORDERED_NODE_SNAPSHOT_TYPE || type === ORDERED_NODE_SNAPSHOT_TYPE; }
function isSingle(type)   { return type === ANY_UNORDERED_NODE_TYPE || type === FIRST_ORDERED_NODE_TYPE; }

// The URL a resolver gives `prefix` — `null` where it gives none, or throws (the exception reported, as a callback
// interface's is: the evaluation goes on to its NamespaceError). A function is called itself; an object's
// `lookupNamespaceURI` is read afresh each time, and called with the object as `this`.
function lookupPrefix(resolver, prefix) {
  try {
    let uri;
    if (isCallable(resolver)) {
      uri = reflectApply(resolver, undefined, [prefix]);
    } else {
      const lookup = resolver.lookupNamespaceURI;
      if (!isCallable(lookup)) throw new TypeError("The resolver's lookupNamespaceURI is not callable.");
      uri = reflectApply(lookup, resolver, [prefix]);
    }
    return uri == null ? null : `${uri}`; // (…ToString: a Symbol throws, where String() would not)
  } catch (e) {
    realmHooks.reportError(e);
    return null;
  }
}

// `expression` parsed, and every prefix it names resolved: the flat [prefix, uri, …] the evaluator takes. A
// SyntaxError for an expression that does not parse (the engine's); a NamespaceError for a prefix the resolver does not
// bind.
function compile(expression, resolver) {
  const prefixes = dom.xpathPrefixes(expression);
  // (…the lists by index: the driver's finds compile too, and no `Array.prototype` method a page replaced takes part)
  const namespaces = listBuild((add) => {
    for (let i = 0; i < prefixes.length; i++) {
      const uri = resolver == null ? null : lookupPrefix(resolver, prefixes[i]);
      if (uri === null) {
        throw new DOMException("The string '" + expression + "' contains unresolvable namespace prefixes.", 'NamespaceError');
      }
      add(prefixes[i]);
      add(uri);
    }
  });
  return { expression, namespaces };
}

// The engine's answer, `compiled` evaluated at `contextNode` — an attribute by its element and its store key, or, of no
// element, by what it is — as a result of type `type`: `[type, value]`, the type ANY_TYPE's where that was asked, a
// node-set's value its nodes in document order.
function answerOf(compiled, contextNode, type) {
  const isAttr = nodeTypeOf(contextNode) === NODE_ATTRIBUTE, owner = isAttr ? attrOwnerOf(contextNode) : contextNode;
  const detached = owner === null ? [contextNode, namespaceOf(contextNode), localNameOf(contextNode), attrValueOf(contextNode), nodeDocumentOf(contextNode)] : undefined;
  const answer = detached
    ? dom.xpathEvaluate(compiled.expression, -1, nodeNameOf(contextNode), compiled.namespaces, type, detached)
    : dom.xpathEvaluate(compiled.expression, nidOf(owner), isAttr ? attrStoreKeyOf(contextNode) : null, compiled.namespaces, type);
  const keys = answer[2];
  if (keys !== undefined) answer[1] = listMap(answer[1], (node, i) => (keys[i] === null ? node : attrNodeFor(node, keys[i])));
  return answer;
}
// (…its arguments converted already)
function evaluate(compiled, contextNode, type) {
  const answer = answerOf(compiled, contextNode, type);
  return new XPathResult(PLATFORM, answer[0], answer[1]);
}
// What `expression` evaluates to from `contextNode` — the nodes of a node-set in document order, or the number, string
// or boolean of an expression that is none: the driver's XPath find (host-queries.js `evaluateXPath`), the evaluator's
// answer as the bindings read it, through no Document or XPathResult member a page could have replaced.
export function selectXPath(expression, contextNode) {
  return answerOf(compile(expression, null), contextNode, ANY_TYPE)[1];
}

// XPathResult, XPathExpression and XPathEvaluator (DOM §8), generated from their IDL: a result and an expression no
// page's to construct, their state internal slots — any realm's code's to read.
const resultOf = (o) => slotsOf(o, 'XPathResult');
// (…a member reading a value of a type the result is not, a TypeError)
function wrongType(s, member) {
  return new TypeError('The result is not of a type ' + member + ' can read (its type is ' + s.type + ').');
}
// (…an iterator over a tree changed since the result was made is invalid — any change to any tree, as Blink keys it on
// its DOM tree version)
const mutatedSince = (s) => s.treeGen !== s.clock();
export const XPathResult = defineXPathResult({
  // (…the tree generation it was made at, and the clock that tells it: the realm's that made it, whichever realm's
  // members ask — each realm counts its own)
  init(slots, type, value) {
    slots.type = type;
    slots.value = value;
    slots.index = 0;
    slots.treeGen = currentTreeGen();
    slots.clock = currentTreeGen;
  },
  get_numberValue(result) {
    const s = resultOf(result);
    if (s.type !== NUMBER_TYPE) throw wrongType(s, 'numberValue');
    return s.value;
  },
  get_stringValue(result) {
    const s = resultOf(result);
    if (s.type !== STRING_TYPE) throw wrongType(s, 'stringValue');
    return s.value;
  },
  get_booleanValue(result) {
    const s = resultOf(result);
    if (s.type !== BOOLEAN_TYPE) throw wrongType(s, 'booleanValue');
    return s.value;
  },
  get_singleNodeValue(result) {
    const s = resultOf(result);
    if (!isSingle(s.type)) throw wrongType(s, 'singleNodeValue');
    return s.value.length ? s.value[0] : null;
  },
  get_invalidIteratorState(result) {
    const s = resultOf(result);
    return isIterator(s.type) && mutatedSince(s);
  },
  get_snapshotLength(result) {
    const s = resultOf(result);
    if (!isSnapshot(s.type)) throw wrongType(s, 'snapshotLength');
    return s.value.length;
  },
  iterateNext(result) {
    const s = resultOf(result);
    if (!isIterator(s.type)) throw wrongType(s, 'iterateNext()');
    if (mutatedSince(s)) throw new DOMException('The document has mutated since the result was returned.', 'InvalidStateError');
    return s.index < s.value.length ? s.value[s.index++] : null;
  },
  snapshotItem(result, index) {
    const s = resultOf(result);
    if (!isSnapshot(s.type)) throw wrongType(s, 'snapshotItem()');
    return index < s.value.length ? s.value[index] : null;
  }
});

const expressionOf = (o) => slotsOf(o, 'XPathExpression');
export const XPathExpression = defineXPathExpression({
  init(slots, compiled) {
    slots.compiled = compiled;
  },
  // (`result`, an XPathResult the caller offers for reuse, may be ignored: a new one is returned)
  evaluate: (expression, contextNode, type) => evaluate(expressionOf(expression).compiled, contextNode, type)
});

// XPathEvaluatorBase, which Document and XPathEvaluator both include: its steps, of arguments their generated bindings
// converted — every one before the resolver is asked anything.
export const xpathEvaluatorBase = {
  createExpression: (expression, resolver) => new XPathExpression(PLATFORM, compile(expression, resolver)),
  evaluate: (expression, contextNode, resolver, type) => evaluate(compile(expression, resolver), contextNode, type)
};
// (…stateless: its slots its brand alone)
export const XPathEvaluator = defineXPathEvaluator({
  construct() {},
  createExpression: (evaluator, expression, resolver) => xpathEvaluatorBase.createExpression(expression, resolver),
  // (…the node itself: a Node's lookupNamespaceURI is the resolver, with no `xml` binding added)
  createNSResolver: (evaluator, nodeResolver) => nodeResolver,
  evaluate: (evaluator, expression, contextNode, resolver, type) => xpathEvaluatorBase.evaluate(expression, contextNode, resolver, type)
});
