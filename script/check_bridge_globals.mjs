// Every free identifier in the bridge's JavaScript, checked against the globals that really exist.
//
// esbuild resolves IMPORTS, and nothing else: a name that is neither declared in its file nor
// imported into it compiles to a global lookup, and the failure surfaces as a runtime
// `ReferenceError` on whatever code path happens to touch it. That has cost a full WPT gate run
// three times — `FALLBACK_ONLY_TAGS` and `flowSides` used in layout.js without an import, and
// `names` read by a function lifted out of the closure that declared it. Worse than a crash is a
// name the WINDOW happens to carry: a stray `name`, `event`, `top` or `parent` resolves to a real
// window property and the code quietly does the wrong thing.
//
// So the allowlist is deliberately SMALL and explicit — empty, now that the bridge reads none of its
// own hooks off the global (engine.js `realmHooks`) nor any of the host's functions (engine.js
// `hostObject`): it spells a global `globalThis.X`, and a bare one costs a line here.
// (Deriving the list instead — from `globalThis.X = …` assignments and the host functions Ruby
// attaches — admitted 872 names to cover 16, including `name`, `event` and every worker-only
// global, which is the bug class this exists to catch.)
import { readFileSync, readdirSync } from 'node:fs';
import { join }                      from 'node:path';
import { runInNewContext }           from 'node:vm';
import * as acorn                    from 'acorn';
import { analyze }                   from 'eslint-scope';

const SRC = 'lib/capybara/simulated/js';
// acorn takes the moving target; eslint-scope wants a number before it will treat a file as a
// module at all.
const PARSE_VERSION = 'latest';
const SCOPE_VERSION = 2025;

// Globals the bridge installs and then reads WITHOUT the `globalThis.` prefix.
const BARE_GLOBALS = [];

// The JS builtins, from a bare VM context — the host's V8, which is the engine the bridge targets.
const builtins = runInNewContext('Object.getOwnPropertyNames(globalThis)');
const known    = new Set([...builtins, ...BARE_GLOBALS]);

// Recursive, so a source moved into a subdirectory keeps being checked rather than quietly dropping
// out of the walk. The built bundle is generated FROM these and is not itself a source.
const sources = readdirSync(SRC, { recursive: true })
  .filter(entry => entry.endsWith('.js') && !entry.endsWith('.bundle.js')).sort()
  .map(entry => ({ path: join(SRC, entry), text: readFileSync(join(SRC, entry), 'utf8') }));

let failures = 0;
// …and every host step registered once. The host and the engine call a step by name (engine.js `hostSteps`), so a second
// `hostSteps.x = …` in another module silently replaces the first — the engine's `settleFontFace` task once ran
// font-metrics.js's step instead of font-face.js's. A default a module sets only where none is registered
// (`if (hostSteps.x === undefined) hostSteps.x = …`) is no registration.
const stepSites = new Map();
for (const { path, text } of sources) {
  let ast;
  try {
    ast = acorn.parse(text, { ecmaVersion: PARSE_VERSION, sourceType: 'module', locations: true, ranges: true });
  } catch (error) {
    console.error(`${path}: ${error.message}`);
    failures++;
    continue;
  }
  for (const [name, line] of [...hostOps(ast), ...hostStepAssignments(ast)]) {
    const sites = stepSites.get(name) ?? [];
    sites.push(`${path}:${line}`);
    stepSites.set(name, sites);
  }
  const { globalScope } = analyze(ast, { ecmaVersion: SCOPE_VERSION, sourceType: 'module' });
  // `through` is every reference the analyzer could not bind to a declaration in any enclosing
  // scope — exactly "this name is not from around here".
  for (const { identifier, from } of globalScope.through) {
    if (known.has(identifier.name)) continue;
    // `typeof X` is how you ASK whether a global exists; it never throws, so it is never a bug.
    if (isTypeofOperand(identifier, from)) continue;
    const { line, column } = identifier.loc.start;
    console.error(`${path}:${line}:${column + 1}: \`${identifier.name}\` is not declared, imported, ` +
                  'or a known global');
    failures++;
  }
}

for (const [name, sites] of stepSites) {
  if (sites.length < 2) continue;
  console.error(`\`hostSteps.${name}\` is registered ${sites.length} times: ${sites.join(', ')}`);
  failures++;
}

// The `[name, line]` of each engine op the host calls as a step (engine.js `HOST_OPS`, registered by a computed key), which
// a module's step of the name would replace.
function hostOps(ast) {
  for (const statement of ast.body) {
    if (statement.type !== 'VariableDeclaration') continue;
    const ops = statement.declarations.find((d) => d.id.type === 'Identifier' && d.id.name === 'HOST_OPS');
    if (ops?.init?.type === 'ArrayExpression') {
      return ops.init.elements.filter((e) => e?.type === 'Literal').map((e) => [e.value, e.loc.start.line]);
    }
  }
  return [];
}

// The `[name, line]` of each `hostSteps.<name> = …` in `ast`, but one an `if` assigns only where the step is undefined.
function hostStepAssignments(ast) {
  const found = [];
  const isStep = (node) => node?.type === 'MemberExpression' && !node.computed && node.object.type === 'Identifier' &&
    node.object.name === 'hostSteps';
  const isDefault = (test, name) => test.type === 'BinaryExpression' && test.operator === '===' && isStep(test.left) &&
    test.left.property.name === name && test.right.type === 'Identifier' && test.right.name === 'undefined';
  (function walk(node, guard) {
    if (node === null || typeof node !== 'object') return;
    if (Array.isArray(node)) { node.forEach((n) => walk(n, guard)); return; }
    if (typeof node.type !== 'string') return;
    if (node.type === 'AssignmentExpression' && node.operator === '=' && isStep(node.left)) {
      const name = node.left.property.name;
      if (!(guard && isDefault(guard, name))) found.push([name, node.loc.start.line]);
    }
    for (const key of Object.keys(node)) {
      if (key === 'loc' || key === 'range') continue;
      walk(node[key], node.type === 'IfStatement' && key === 'consequent' ? node.test : guard);
    }
  })(ast, null);
  return found;
}

// eslint-scope hands back the reference, not its parent, so ask the enclosing scope's AST for the
// `typeof` that wraps it.
function isTypeofOperand(identifier, scope) {
  let found = false;
  (function walk(node) {
    if (found || node === null || typeof node !== 'object') return;
    if (Array.isArray(node)) { node.forEach(walk); return; }
    if (typeof node.type !== 'string') return;
    if (node.type === 'UnaryExpression' && node.operator === 'typeof' && node.argument === identifier) {
      found = true;
      return;
    }
    for (const key of Object.keys(node)) if (key !== 'loc' && key !== 'range') walk(node[key]);
  })(scope.block);
  return found;
}

if (failures) {
  console.error(`\n${failures} undefined reference${failures === 1 ? '' : 's'} or host step${failures === 1 ? '' : 's'} registered twice in ${SRC}.\n` +
                'Import it, spell it `globalThis.X`, or — if it really is a bare global the bridge ' +
                'installs — add it to BARE_GLOBALS in script/check_bridge_globals.mjs. Name a host step ' +
                'no other module registers.');
  process.exit(1);
}
console.log(`${sources.length} bridge sources: no undefined references, ${stepSites.size} host steps each registered once ` +
            `(${builtins.length} builtins, ${BARE_GLOBALS.length} bare globals)`);
