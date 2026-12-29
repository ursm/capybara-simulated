// The Sanitizer API (HTML "HTML sanitization"): what of a markup `setHTML()`, `parseHTML()` and, given a `sanitizer`, the
// methods named Unsafe keep. A configuration — its built-in ones, what a page's comes to, what a Sanitizer's methods
// make of it — is the engine's (sanitizer.rs), and here a text: "default", or its canonical JSON. The parser takes out
// what one does not keep as it parses (html_sanitize.rs).
//
// The interface is made as a realm first needs it (interface-objects.js), as the SVG DOM's values are: a page that never
// asks for it has none.
import { LAZY_INTERFACES, sanitizerDefinitions } from './generated/bindings.js';
import { dom } from './engine.js';
import { interfacesMade, registerLazyInterfaces } from './interface-objects.js';
import { InternalSet, jsonParse } from './intrinsics.js';
import { registerInterfacesMadeAsAsked, slotsOf } from './webidl.js';

registerInterfacesMadeAsAsked(new InternalSet(LAZY_INTERFACES.sanitizer), (name) => (o) => slotsOf(o, name) !== undefined);

const slotsOfSanitizer = (o) => slotsOf(o, 'Sanitizer');

// The configuration `sanitizer` — "default", a Sanitizer or a SanitizerConfig — makes for a parse, `safe` or not
// (undefined: one that keeps the whole of a markup), or for a Sanitizer of its own.
function configurationOf(sanitizer, safe, own) {
  const config = dom.sanitizerConfig(slotsOfSanitizer(sanitizer)?.config ?? sanitizer, safe, own);
  if (config === null) throw new TypeError('Invalid Sanitizer configuration.');
  return config;
}
// "Get a sanitizer config from options."
export const sanitizerOf = (options, safe) => configurationOf(options.sanitizer, safe, false);

let made = null;
registerLazyInterfaces(LAZY_INTERFACES.sanitizer, (name) => (made ??= makeSanitizer())[name]);

function makeSanitizer() {
  // A method that changes the configuration: whether it did.
  const changing = (method) => (self, argument) => {
    const slots = slotsOfSanitizer(self), config = dom.sanitizerChange(slots.config, method, argument);
    if (config === null) return false;
    slots.config = config;
    return true;
  };
  const Sanitizer = sanitizerDefinitions().defineSanitizer({
    construct(slots, configuration) { slots.config = configurationOf(configuration, false, true); },
    get: (self) => jsonParse(dom.sanitizerGet(slotsOfSanitizer(self).config)),
    allowElement: changing('allowElement'),
    removeElement: changing('removeElement'),
    replaceElementWithChildren: changing('replaceElementWithChildren'),
    allowProcessingInstruction: changing('allowProcessingInstruction'),
    removeProcessingInstruction: changing('removeProcessingInstruction'),
    allowAttribute: changing('allowAttribute'),
    removeAttribute: changing('removeAttribute'),
    setComments: changing('setComments'),
    setDataAttributes: changing('setDataAttributes'),
    setJavascriptURLs: changing('setJavascriptURLs'),
    removeUnsafe: changing('removeUnsafe')
  });
  return interfacesMade({ __proto__: null, Sanitizer });
}
