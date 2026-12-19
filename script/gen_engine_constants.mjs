// Generate the engine's numeric codes the bindings share — what an engine op answers or is asked by (a fetch's route, a
// subresource verdict's bits, a parser step, a key gesture's turn) — from the Rust that defines them, one module per
// Rust module: lib/capybara/simulated/js/src/generated/engine/<module>.js, of ext/csim_native/src/<module>.rs. A module
// holds the constants the bindings import of it, and nothing else: an import names its Rust module, so a code is
// declared in one place and read under its name in both, and a copy can't drift.
//
//   node script/gen_engine_constants.mjs           # write the modules the bindings import
//   node script/gen_engine_constants.mjs --check   # fail where one written is not what the Rust says now
//
// A constant is a Rust `const NAME: <integer type> = <integer literal>;` of the module (decimal or hex, negative or not,
// digits separated or not), a literal shifted by one (`1 << 5`, a flag's), the type's MAX (`u32::MAX`), or a float's that
// is a whole number (`-1.0`, a code an f64 list carries); or a variant of an enum of the module whose every variant gives
// its discriminant (`enum Refusal { ParentKind = 1, … }`), named as its enum and its variant are in SCREAMING_SNAKE_CASE
// (`REFUSAL_PARENT_KIND`) — an enum any variant of which counts on from the one before is none, as its discriminants
// need not be the codes it is answered by. A name the module defines twice, or as anything else, is an error, not a
// guess.

import { readFileSync, readdirSync, writeFileSync, mkdirSync, existsSync, rmSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const SRC = join(ROOT, 'lib', 'capybara', 'simulated', 'js', 'src');
const OUT = join(SRC, 'generated', 'engine');
const RUST = join(ROOT, 'ext', 'csim_native', 'src');

// What the bindings import, by Rust module: `import { A, B as C } from './generated/engine/<module>.js'` (and the
// `export { … } from` that passes one on), each the Rust name.
const IMPORT = /(?:import|export)\s*\{([^}]*)\}\s*from\s*'\.\/generated\/engine\/(\w+)\.js'/g;
const wanted = new Map();
for (const entry of readdirSync(SRC, { recursive: true }).filter((e) => e.endsWith('.js') && !e.startsWith('generated')).sort()) {
  for (const [, names, module] of readFileSync(join(SRC, entry), 'utf8').matchAll(IMPORT)) {
    const set = wanted.get(module) ?? wanted.set(module, new Set()).get(module);
    for (const name of names.split(',').map((n) => n.trim().split(/\s+as\s+/)[0]).filter(Boolean)) set.add(name);
  }
}

// A Rust module's integer constants, by name: its value's text as JS reads it, and the line that declares it.
const INTEGER = '-?(?:0x[0-9a-fA-F_]+|[0-9][0-9_]*)';
const CONST = new RegExp(`^\\s*(?:pub(?:\\([a-z]+\\))? )?const ([A-Z][A-Z0-9_]*): *(?:[iu](?:8|16|32|64|size) = (${INTEGER}(?: << ${INTEGER})?|([iu](?:8|16|32|64))::MAX)|f64 = (${INTEGER})\\.0);`);
const DECLARED = /^\s*(?:pub(?:\([a-z]+\))? )?(?:const|static) ([A-Z][A-Z0-9_]*)\b/;
const ENUM = /^\s*(?:pub(?:\([a-z]+\))? )?enum ([A-Z][A-Za-z0-9]*) \{\s*$/;
const VARIANT = new RegExp(`^\\s*([A-Z][A-Za-z0-9]*)(?: = (${INTEGER}))?,?\\s*$`);
const MAX = { u8: '0xff', u16: '0xffff', u32: '0xffffffff', u64: '0xffffffffffffffff', i8: '127', i16: '32767', i32: '2147483647', i64: '9223372036854775807' };
const screaming = (camel) => camel.replace(/([a-z0-9])([A-Z])/g, '$1_$2').replace(/([A-Z])([A-Z][a-z])/g, '$1_$2').toUpperCase();
const valueOf = (text) => text.replace(/_/g, '').replace(/^(-?)0x/, '$10x');
function constantsOf(module) {
  const path = join(RUST, `${module}.rs`);
  if (!existsSync(path)) throw new Error(`generated/engine/${module}.js: no ext/csim_native/src/${module}.rs`);
  const found = new Map();
  const define = (name, value, line) => found.set(name, found.has(name) ? { duplicate: true } : { value, line });
  // (…an enum's variants, gathered until its closing brace: its constants where every one gives its discriminant)
  let inEnum = null;
  readFileSync(path, 'utf8').split('\n').forEach((line, i) => {
    if (inEnum) {
      if (/^\s*\}/.test(line)) {
        if (inEnum.explicit) for (const [variant, value, at] of inEnum.variants) define(`${screaming(inEnum.name)}_${screaming(variant)}`, value, at);
        inEnum = null;
        return;
      }
      const variant = line.match(VARIANT);
      if (variant) {
        inEnum.variants.push([variant[1], variant[2] === undefined ? null : valueOf(variant[2]), i + 1]);
        if (variant[2] === undefined) inEnum.explicit = false;
      } else if (!/^\s*(?:\/\/.*|#\[.*\])?\s*$/.test(line)) {
        inEnum.explicit = false;
      }
      return;
    }
    const opened = line.match(ENUM);
    if (opened) {
      inEnum = { name: opened[1], variants: [], explicit: true };
      return;
    }
    const declared = line.match(DECLARED);
    if (!declared) return;
    const literal = line.match(CONST);
    const value = !literal ? null : literal[3] ? MAX[literal[3]] : valueOf(literal[2] ?? literal[4]);
    define(declared[1], value, i + 1);
  });
  return found;
}

const modules = new Map();
const failures = [];
for (const [module, names] of [...wanted].sort(([a], [b]) => (a < b ? -1 : 1))) {
  const found = constantsOf(module);
  const lines = [];
  for (const name of [...names].sort((a, b) => (found.get(a)?.line ?? 0) - (found.get(b)?.line ?? 0) || (a < b ? -1 : 1))) {
    const c = found.get(name);
    if (!c) failures.push(`${module}.rs defines no constant ${name}`);
    else if (c.duplicate) failures.push(`${module}.rs defines ${name} more than once`);
    else if (c.value === null) failures.push(`${module}.rs:${c.line}: ${name} is no integer literal`);
    else lines.push(`export const ${name} = ${c.value};`);
  }
  modules.set(module, `// GENERATED by script/gen_engine_constants.mjs from ext/csim_native/src/${module}.rs — do not edit.\n\n${lines.join('\n')}\n`);
}
if (failures.length) {
  console.error(`The engine's constants the bindings import:\n${failures.map((f) => `  ${f}`).join('\n')}`);
  process.exit(1);
}

const written = existsSync(OUT) ? readdirSync(OUT).filter((e) => e.endsWith('.js')) : [];
if (process.argv.includes('--check')) {
  const stale = [
    ...[...modules].filter(([m, text]) => !existsSync(join(OUT, `${m}.js`)) || readFileSync(join(OUT, `${m}.js`), 'utf8') !== text).map(([m]) => m),
    ...written.map((e) => e.replace(/\.js$/, '')).filter((m) => !modules.has(m))
  ];
  if (stale.length) {
    console.error(`generated/engine is not what the Rust says now (${stale.join(', ')}): run node script/gen_engine_constants.mjs`);
    process.exit(1);
  }
} else {
  mkdirSync(OUT, { recursive: true });
  for (const e of written) if (!modules.has(e.replace(/\.js$/, ''))) rmSync(join(OUT, e));
  for (const [m, text] of modules) writeFileSync(join(OUT, `${m}.js`), text);
}
