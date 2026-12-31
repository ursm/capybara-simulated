// The CSS Custom Highlight API: `Highlight`, a set of ranges with a priority, and the document's registry of them by the name
// `::highlight()` selects each by, `CSS.highlights`. What they show is the engine's to paint (highlights.rs), which asks for
// what is registered as it does (`highlightsOf`).
//
// The interfaces are made as a realm first needs them (interface-objects.js): a page that never asks for one has none.
import { LAZY_INTERFACES, highlightsDefinitions } from './generated/bindings.js';
import { rangePoints } from './dom-nodes.js';
import { dom, entriesOf, listEach, listMap, listPush, membersOf, pageList, valuesOf } from './engine.js';
import { interfacesMade, registerLazyInterfaces } from './interface-objects.js';
import { InternalMap, InternalSet } from './intrinsics.js';
import { ensureLayout } from './layout.js';
import { REALM as NATIVE_REALM } from './native-query-shadow.js';
import { nidOf } from './node-identity.js';
import { LAY_OUT_SHOWN } from './generated/engine/walk_ops.js';
import { PLATFORM, registerInterfacesMadeAsAsked, slotsOf } from './webidl.js';

registerInterfacesMadeAsAsked(new InternalSet(LAZY_INTERFACES.highlights), (name) => (o) => slotsOf(o, name) !== undefined);

const highlightOf = (o) => slotsOf(o, 'Highlight');
const registered = (o) => slotsOf(o, 'HighlightRegistry').map;

let made = null;
const highlightInterfaces = () => (made ??= makeInterfaces());
registerLazyInterfaces(LAZY_INTERFACES.highlights, (name) => highlightInterfaces()[name]);

// The document's registry, once a page has asked for it.
let registry = null;
export const highlightRegistry = () => (registry ??= new (highlightInterfaces().HighlightRegistry)(PLATFORM));

function makeInterfaces() {
  const definitions = highlightsDefinitions();
  const Highlight = definitions.defineHighlight({
    construct(slots, ranges) {
      slots.ranges = new InternalSet();
      slots.priority = 0;
      slots.type = 'highlight';
      listEach(ranges, (range) => { slots.ranges.add(range); });
    },
    setOf: (highlight) => highlightOf(highlight).ranges,
    get_priority: (highlight) => highlightOf(highlight).priority,
    set_priority(highlight, priority) { highlightOf(highlight).priority = priority; },
    get_type: (highlight) => highlightOf(highlight).type,
    set_type(highlight, type) { highlightOf(highlight).type = type; }
  });
  const HighlightRegistry = definitions.defineHighlightRegistry({
    init(slots) { slots.map = new InternalMap(); },
    mapOf: registered,
    highlightsFromPoint(self, x, y, { shadowRoots }) {
      if (registered(self).size === 0) return pageList();
      ensureLayout(LAY_OUT_SHOWN);
      const highlights = valuesOf(registered(self)), roots = listMap(shadowRoots, nidOf), hits = pageList();
      // (…each of those there, the topmost first, by its place in the registry, then its ranges by theirs in it)
      listEach(dom.highlightsFromPoint(x, y, roots, listed(self)), (places) => {
        const highlight = highlights[places[0]], own = membersOf(highlightOf(highlight).ranges), ranges = pageList();
        for (let i = 1; i < places.length; i++) listPush(ranges, own[places[i]]);
        listPush(hits, { highlight, ranges });
      });
      return hits;
    }
  });
  return interfacesMade({ __proto__: null, Highlight, HighlightRegistry });
}

// The highlights of a registry as the engine reads them, in the order they were registered: each its name, its priority and the
// points of its ranges.
const listed = (self) => listMap(entriesOf(registered(self)), (entry) => {
  const { priority, ranges } = highlightOf(entry[1]);
  return [entry[0], priority, listMap(membersOf(ranges), rangePoints)];
});
NATIVE_REALM.highlights = () => (registry === null || registered(registry).size === 0 ? undefined : listed(registry));
