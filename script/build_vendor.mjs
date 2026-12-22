// Bundles the vendored libraries (vendor/src/vendor.entry.js) into vendor/js/vendor.bundle.js, which the snapshot loads
// before the bindings — inside a function whose parameters are the ECMAScript intrinsics as they are as it loads, as the
// bindings' bundle is (bundle_intrinsics.mjs): a bare `Promise` of the polyfill's is the realm's own. web-streams-polyfill
// keeps its queues as Arrays it grows with `push`; an element written into one would meet a setter a page put on
// Array.prototype's index, and hand it a stream's internal record — so each of its empty array literals, and the
// literal its queue's chunk is made of holding its first element (`_elements: [e]`), is made an internal list as it is
// bundled (vendor/src/internal-list.js). Its other literals are left Arrays: the lists it hands a page (`tee()`'s
// branches, a cancel's reasons) and the arguments it applies a callback to. Its microtasks are the driver's own steps,
// queued through the realm's own `Promise`: the function's `queueMicrotask` is a parameter it is given nothing for, so
// the polyfill, finding none, falls back on a promise reaction — not the page's `queueMicrotask`, which a fake-timer
// library replaces (the first one the polyfill met it would keep for good) and whose callbacks are asked whether their
// realm's document is still fully active (webidl.js `callbackRetired`).
//
// One step of its pipe is patched as well. ReadableStreamPipeTo reads and writes "in parallel" (Streams §4.9.4 step 15)
// — never inside the `enqueue()` that hands it a chunk, which the polyfill's read request would write at once, the
// page's call still on the stack (WPT streams/piping/general-addition). So a chunk it is handed by a read it left
// pending is written in a microtask, as the tee's read requests write theirs; one it takes off the source's queue in
// its own step, as it goes, is written there, so that the destination's backpressure is still asked before the next.
//
// A build that finds no file of the polyfill's to patch, or no literal, microtask queuing or pipe step in one to patch,
// fails: a version that moved them would otherwise go out unpatched.
import * as esbuild from 'esbuild';
import { parse } from 'acorn';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { INTRINSICS, intrinsicArguments } from './bundle_intrinsics.mjs';

const INTERNAL_LIST = fileURLToPath(new URL('../vendor/src/internal-list.js', import.meta.url));

const rewritten = new Set();
const propertyName = (property) => (property.computed ? undefined : property.key.name ?? property.key.value);
// (…every node of a tree, each handed its parent too)
function walk(node, visit, parent = null) {
  if (!node || typeof node.type !== 'string') return;
  visit(node, parent);
  for (const key in node) {
    const value = node[key];
    if (Array.isArray(value)) value.forEach((child) => walk(child, visit, node));
    else if (value && typeof value.type === 'string') walk(value, visit, node);
  }
}
const contains = (node, name) => {
  let found = false;
  walk(node, (n) => { found ||= n.type === 'Identifier' && n.name === name; });
  return found;
};
const polyfillPatches = {
  name: 'polyfill-patches',
  setup(build) {
    build.onLoad({ filter: /web-streams-polyfill[\\/]dist[\\/].*\.mjs$/ }, async (args) => {
      const source = await readFile(args.path, 'utf8');
      const fail = (what) => { throw new Error(`build_vendor: ${args.path} ${what}`); };
      const edits = [];
      let lists = 0, microtask = null, pipeStep = null, pipeChunkSteps = null;
      walk(parse(source, { ecmaVersion: 'latest', sourceType: 'module' }), (node, parent) => {
        if (node.type === 'ArrayExpression' && node.elements.length === 0) {
          lists++;
          edits.push({ start: node.start, end: node.end, text: '__csimInternalList()' });
        }
        if (node.type === 'Property' && propertyName(node) === '_elements' && node.value.type === 'ArrayExpression' && node.value.elements.length > 0) {
          // (…its elements bare names, as the polyfill writes them, rewritten as they are: no literal inside one to rewrite first)
          if (!node.value.elements.every((element) => element?.type === 'Identifier')) fail("makes a queue's chunk of something other than names");
          lists++;
          edits.push({ start: node.value.start, end: node.value.end, text: `__csimInternalList(${node.value.elements.map((e) => e.name).join(', ')})` });
        }
        if (node.type === 'VariableDeclarator' && node.init?.type === 'ArrowFunctionExpression' && contains(node.init, 'queueMicrotask')) microtask = node.id.name;
        if (node.type === 'MethodDefinition' && parent.type === 'ClassBody' && parent.body.some((m) => m.type === 'MethodDefinition' && propertyName(m) === '_pipeStep')) {
          if (propertyName(node) === '_pipeStep') pipeStep = node;
          if (propertyName(node) === '_chunkSteps') pipeChunkSteps = node;
        }
      });
      if (lists === 0) fail('has no empty array literal to make an internal list');
      if (microtask === null || pipeStep === null || pipeChunkSteps === null) fail("has no microtask queuing, or no pipe's read request, to patch");
      const loop = pipeStep.value.body.body.find((statement) => statement.type === 'ForStatement');
      if (loop === undefined) fail("reads no queued chunk in a loop of its pipe's step");
      edits.push(
        { start: loop.start, end: loop.start, text: 'try{this._readingQueued=!0;' },
        { start: loop.end, end: loop.end, text: '}finally{this._readingQueued=!1}' },
        { start: pipeChunkSteps.key.start, end: pipeChunkSteps.key.end, text: '_writeChunk' },
        { start: pipeChunkSteps.end, end: pipeChunkSteps.end, text: `_chunkSteps(e){this._readingQueued?this._writeChunk(e):${microtask}(()=>this._writeChunk(e))}` }
      );
      rewritten.add(args.path);
      let contents = source;
      for (const edit of edits.sort((a, b) => b.start - a.start)) contents = contents.slice(0, edit.start) + edit.text + contents.slice(edit.end);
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
  plugins:     [polyfillPatches],
  logLevel:    'warning'
});

if (rewritten.size === 0) throw new Error('build_vendor: no file of web-streams-polyfill was loaded to patch');
