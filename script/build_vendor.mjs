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
// And its "ReadableStreamDefaultReaderRead" is exported beside its interfaces, `readerRead`: what reads a chunk by a read
// request, as Fetch reads a body, where a reader's `read()` resolves a promise with an object.
//
// A build that finds no file of the polyfill's to patch, or no literal, microtask queuing or pipe step in one to patch,
// fails: a version that moved them would otherwise go out unpatched. The packages it bundles are recorded for the
// third-party notices (bundled_packages.mjs).
import * as esbuild from 'esbuild';
import { parse } from 'acorn';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { INTRINSICS, intrinsicArguments } from './bundle_intrinsics.mjs';
import { recordBundledPackages } from './bundled_packages.mjs';

const INTERNAL_LIST = fileURLToPath(new URL('../vendor/src/internal-list.js', import.meta.url));
const PLATFORM = fileURLToPath(new URL('../vendor/src/platform.js', import.meta.url));
// (…the intrinsics it reads of a global as it runs, each by the name platform.js takes it as; and any function's `call`
// it calls — its PerformPromiseThen's, a pipe's shutdown action's — which it reads off Function.prototype as it runs)
const CALL = '.call';
const CALL_TIME_INTRINSICS = {
  'Object.prototype.hasOwnProperty.call': '__csimHasOwn',
  'Object.create':                        '__csimObjectCreate',
  'Function.prototype.apply.call':        '__csimApply',
  'ArrayBuffer.isView':                   '__csimIsView',
  'Math.min':                             '__csimMathMin',
  'Promise.all':                          '__csimPromiseAll'
};
// (…and those it takes of a global as it loads)
const LOAD_TIME_INTRINSICS = {
  'Promise.resolve':        '__csimResolvedPromise',
  'Promise.prototype.then': '__csimThen'
};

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
const memberPath = (node) => {
  if (node.type === 'Identifier') return node.name;
  if (node.type !== 'MemberExpression' || node.computed || node.property.type !== 'Identifier') return undefined;
  const object = memberPath(node.object);
  return object === undefined ? undefined : `${object}.${node.property.name}`;
};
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
      let lists = 0, chunkLists = 0, readerRead = null, microtask = null, pipeStep = null, pipeChunkSteps = null;
      const program = parse(source, { ecmaVersion: 'latest', sourceType: 'module' });
      // (…its interfaces: the classes it exports)
      const interfaces = new Set();
      for (const statement of program.body) {
        if (statement.type === 'ExportNamedDeclaration') for (const specifier of statement.specifiers) interfaces.add(specifier.local.name);
      }
      // (…each patch counted by what it patches: one that finds nothing to patch fails the build, by its name)
      const stamps = new Map(), brandChecks = new Map(), intrinsics = new Map();
      const count = (counts, key) => counts.set(key, (counts.get(key) ?? 0) + 1);
      const branded = new Set();
      walk(program, (node, parent) => {
        if (node.type === 'ArrayExpression' && node.elements.length === 0) {
          lists++;
          edits.push({ start: node.start, end: node.end, text: '__csimInternalList()' });
        }
        if (node.type === 'Property' && propertyName(node) === '_elements' && node.value.type === 'ArrayExpression' && node.value.elements.length > 0) {
          // (…its elements bare names, as the polyfill writes them, rewritten as they are: no literal inside one to rewrite first)
          if (!node.value.elements.every((element) => element?.type === 'Identifier')) fail("makes a queue's chunk of something other than names");
          chunkLists++;
          edits.push({ start: node.value.start, end: node.value.end, text: `__csimInternalList(${node.value.elements.map((e) => e.name).join(', ')})` });
        }
        if (node.type === 'VariableDeclarator' && node.init?.type === 'ArrowFunctionExpression' && contains(node.init, 'queueMicrotask')) microtask = node.id.name;
        // (…"ReadableStreamDefaultReaderRead", which `read()` calls with the reader and a read request)
        if (node.type === 'VariableDeclarator' && node.init?.type === 'ClassExpression' && node.id.name === 'ReadableStreamDefaultReader') {
          const read = node.init.body.body.find((m) => m.type === 'MethodDefinition' && propertyName(m) === 'read');
          walk(read, (n) => {
            if (n.type === 'CallExpression' && n.callee.type === 'Identifier' && n.arguments.length === 2 && n.arguments[0].type === 'ThisExpression') readerRead = n.callee.name;
          });
        }
        // An interface's brand: stamped by its constructor, and on what it `Object.create`s of its prototype; asked by its
        // brand check in place of `instanceof`.
        if (node.type === 'VariableDeclarator' && node.init?.type === 'ClassExpression' && interfaces.has(node.id.name)) {
          const ctor = node.init.body.body.find((m) => m.type === 'MethodDefinition' && m.kind === 'constructor');
          if (ctor === undefined) fail(`has no constructor of ${node.id.name} to brand its objects`);
          count(stamps, node.id.name);
          edits.push({ start: ctor.value.body.start + 1, end: ctor.value.body.start + 1, text: `__csimBrand(this,${JSON.stringify(node.id.name)});` });
        }
        if (node.type === 'CallExpression' && memberPath(node.callee) === 'Object.create' && node.arguments.length === 1) {
          const name = memberPath(node.arguments[0])?.match(/^(\w+)\.prototype$/)?.[1];
          if (interfaces.has(name)) {
            edits.push({ start: node.end, end: node.end, text: `,${JSON.stringify(name)})` });
            edits.push({ start: node.callee.start, end: node.callee.end, text: '__csimBrand(__csimObjectCreate' });
            branded.add(node.callee);
          }
        }
        if (node.type === 'BinaryExpression' && node.operator === 'instanceof' && node.right.type === 'Identifier' && interfaces.has(node.right.name)) {
          if (node.left.type !== 'Identifier') fail(`brand-checks something other than a name as ${node.right.name}`);
          count(brandChecks, node.right.name);
          edits.push({ start: node.start, end: node.end, text: `__csimHasBrand(${node.left.name},${JSON.stringify(node.right.name)})` });
        }
        if (node.type === 'MemberExpression' && CALL_TIME_INTRINSICS[memberPath(node)] !== undefined && parent.type === 'CallExpression' && parent.callee === node && !branded.has(node)) {
          count(intrinsics, memberPath(node));
          edits.push({ start: node.start, end: node.end, text: CALL_TIME_INTRINSICS[memberPath(node)] });
        } else if (node.type === 'MemberExpression' && LOAD_TIME_INTRINSICS[memberPath(node)] !== undefined) {
          count(intrinsics, memberPath(node));
          edits.push({ start: node.start, end: node.end, text: LOAD_TIME_INTRINSICS[memberPath(node)] });
        } else if (node.type === 'MemberExpression' && !node.computed && node.property.name === 'call' && parent.type === 'CallExpression' && parent.callee === node) {
          // (…`f.call(a, …)` as `__csimCall(f, a, …)`: the function first, its arguments after it as they are)
          count(intrinsics, CALL);
          edits.push({ start: node.object.end, end: parent.arguments.length === 0 ? parent.end - 1 : parent.arguments[0].start, text: parent.arguments.length === 0 ? '' : ',' });
          edits.push({ start: node.start, end: node.start, text: '__csimCall(' });
        }
        if (node.type === 'MethodDefinition' && parent.type === 'ClassBody' && parent.body.some((m) => m.type === 'MethodDefinition' && propertyName(m) === '_pipeStep')) {
          if (propertyName(node) === '_pipeStep') pipeStep = node;
          if (propertyName(node) === '_chunkSteps') pipeChunkSteps = node;
        }
      });
      if (lists === 0) fail('has no empty array literal to make an internal list');
      if (chunkLists === 0) fail("makes no queue's chunk of a literal (`_elements: [e]`) to make an internal list");
      for (const name of interfaces) {
        if (stamps.get(name) !== 1) fail(`brands ${name}'s objects in ${stamps.get(name) ?? 0} constructors, not one`);
        if (!brandChecks.has(name)) fail(`has no brand check of ${name} to ask its brand`);
      }
      for (const path of [...Object.keys(CALL_TIME_INTRINSICS), ...Object.keys(LOAD_TIME_INTRINSICS), CALL]) {
        if (!intrinsics.has(path)) fail(`reads no ${path}, where it is patched to`);
      }
      if (readerRead === null) fail("has no read of a default reader's by a read request to export");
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
      const imports = [
        `import { internalList as __csimInternalList } from ${JSON.stringify(INTERNAL_LIST)};`,
        'import {',
        '  apply as __csimApply, brand as __csimBrand, call as __csimCall, hasBrand as __csimHasBrand,',
        '  hasOwn as __csimHasOwn, isView as __csimIsView, mathMin as __csimMathMin, objectCreate as __csimObjectCreate,',
        `  promiseAll as __csimPromiseAll, resolvedPromise as __csimResolvedPromise, then as __csimThen } from ${JSON.stringify(PLATFORM)};`
      ];
      return { contents: `${imports.join('\n')}\n${contents}\nexport { ${readerRead} as readerRead };`, loader: 'js' };
    });
  }
};

const OUTFILE = 'vendor/js/vendor.bundle.js';
const { metafile } = await esbuild.build({
  entryPoints: ['vendor/src/vendor.entry.js'],
  bundle:      true,
  format:      'iife',
  // (…its identifiers left as they are, the names its classes and functions take from their bindings with them: no
  // `keepNames`, whose `__name` defines each function's `name` as it is made — the pull algorithm's callbacks at every
  // pull — through a descriptor that inherits from Object.prototype, where a page's `get` or `set` makes it throw)
  minifyWhitespace: true,
  minifySyntax:     true,
  globalName:  '__csimVendor',
  banner:      { js: `globalThis.__csimVendor = ((${INTRINSICS.join(', ')}, queueMicrotask) => {` },
  footer:      { js: `return __csimVendor; })(${intrinsicArguments()});` },
  outfile:     OUTFILE,
  plugins:     [polyfillPatches],
  metafile:    true,
  logLevel:    'warning'
});

if (rewritten.size === 0) throw new Error('build_vendor: no file of web-streams-polyfill was loaded to patch');
recordBundledPackages(metafile, OUTFILE);
