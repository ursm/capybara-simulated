// Bundles the vendored libraries (vendor/src/vendor.entry.js) into vendor/js/vendor.bundle.js, which the snapshot loads
// before the bindings — inside a function whose parameters are the ECMAScript intrinsics as they are as it loads, as the
// bindings' bundle is (bundle_intrinsics.mjs): a bare `Promise` of the polyfill's is the realm's own. web-streams-polyfill
// keeps its queues as Arrays it grows with `push`; an element written into one would meet a setter a page put on
// Array.prototype's index, and hand it a stream's internal record — so each of its empty array literals, and the
// literal its queue's chunk is made of holding its first element (`_elements: [e]`), is made an internal list as it is
// bundled (vendor/src/internal-list.js), its code otherwise untouched. Its other literals are left Arrays: the lists it
// hands a page (`tee()`'s branches, a cancel's reasons) and the arguments it applies a callback to. A build that finds
// no file of the polyfill's to rewrite, or no literal in one, fails: a version that moved its files would otherwise go
// out with its lists the page's again. Its microtasks are the driver's own steps, queued through the realm's own `Promise`: the
// function's `queueMicrotask` is a parameter it is given nothing for, so the polyfill, finding none, falls back on a
// promise reaction — not the page's `queueMicrotask`, which a fake-timer library replaces (the first one the polyfill met
// it would keep for good) and whose callbacks are asked whether their realm's document is still fully active
// (webidl.js `callbackRetired`).
import * as esbuild from 'esbuild';
import { parse } from 'acorn';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { INTRINSICS, intrinsicArguments } from './bundle_intrinsics.mjs';

const INTERNAL_LIST = fileURLToPath(new URL('../vendor/src/internal-list.js', import.meta.url));

const rewritten = new Map();
const propertyName = (property) => (property.computed ? undefined : property.key.name ?? property.key.value);
const internalLists = {
  name: 'internal-lists',
  setup(build) {
    build.onLoad({ filter: /web-streams-polyfill[\\/]dist[\\/].*\.mjs$/ }, async (args) => {
      const source = await readFile(args.path, 'utf8');
      const literals = [];
      const walk = (node) => {
        if (!node || typeof node.type !== 'string') return;
        if (node.type === 'ArrayExpression' && node.elements.length === 0) literals.push(node);
        if (node.type === 'Property' && propertyName(node) === '_elements' && node.value.type === 'ArrayExpression' && node.value.elements.length > 0) {
          // (…its elements bare names, as the polyfill writes them, rewritten as they are: no literal inside one to rewrite first)
          if (!node.value.elements.every((element) => element?.type === 'Identifier')) {
            throw new Error(`build_vendor: ${args.path} makes a queue's chunk of something other than names`);
          }
          literals.push(node.value);
        }
        for (const key in node) {
          const value = node[key];
          if (Array.isArray(value)) value.forEach(walk);
          else if (value && typeof value.type === 'string') walk(value);
        }
      };
      walk(parse(source, { ecmaVersion: 'latest', sourceType: 'module' }));
      rewritten.set(args.path, literals.length);
      let contents = source;
      for (const node of literals.sort((a, b) => b.start - a.start)) {
        const elements = node.elements.map((element) => element.name).join(', ');
        contents = `${contents.slice(0, node.start)}__csimInternalList(${elements})${contents.slice(node.end)}`;
      }
      return { contents: `import { internalList as __csimInternalList } from ${JSON.stringify(INTERNAL_LIST)};\n${contents}`, loader: 'js' };
    });
  }
};

await esbuild.build({
  entryPoints: ['vendor/src/vendor.entry.js'],
  bundle:      true,
  format:      'iife',
  keepNames:   true,
  minify:      true,
  globalName:  '__csimVendor',
  banner:      { js: `globalThis.__csimVendor = ((${INTRINSICS.join(', ')}, queueMicrotask) => {` },
  footer:      { js: `return __csimVendor; })(${intrinsicArguments()});` },
  outfile:     'vendor/js/vendor.bundle.js',
  plugins:     [internalLists],
  logLevel:    'warning'
});

if (rewritten.size === 0) throw new Error('build_vendor: no file of web-streams-polyfill was loaded to rewrite its lists');
for (const [path, count] of rewritten) {
  if (count === 0) throw new Error(`build_vendor: ${path} has no empty array literal to make an internal list`);
}
