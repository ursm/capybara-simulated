// Every number the bindings or the engine keep of a Web IDL constant — a `nodeType`, a `readyState`, an `XPathResult`
// type, a DOMException's legacy code — the IDL's own value. The interface objects have theirs from the generated bindings
// (gen_bindings.mjs `defineConstants`), which read it off the IDL; a copy of one written by hand, in the JS of the bindings
// or the Rust of the engine, says whose it is on the line that declares it, and is held to the IDL here:
//
//   const OPENED = 1, HEADERS_RECEIVED = 2, LOADING = 3, DONE = 4;   // IDL: XMLHttpRequest
//   export const NODE_ELEMENT = 1;                                    // IDL: Node.ELEMENT_NODE
//   const READY_STATE_OPEN: u32 = 1;                                  // IDL: WebSocket.OPEN
//
// `IDL: <interface>` holds each constant the line declares to the interface's constant of its name, `IDL: <interface>.<name>`
// the one it declares to that constant. And a constant declared with no such word whose name and value are an IDL
// constant's is an error too — a copy that would drift unseen — unless the line says it is none (`not IDL`: a state of the
// engine's own that happens to share a name and a number with one, a font face's LOADING).
import { parseAll } from '@webref/idl';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const SOURCES = [
  ['lib/capybara/simulated/js/src', '.js'],
  ['ext/csim_native/src', '.rs']
];

// Every IDL constant, by interface (an interface mixin's, a callback interface's and a namespace's too), its value a number.
const constants = new Map();
const byName = new Map();
for (const defs of Object.values(await parseAll())) {
  for (const d of defs) {
    for (const m of d.members || []) {
      if (m.type !== 'const') continue;
      const value = Number(m.value.value);
      constants.set(`${d.name}.${m.name}`, value);
      byName.set(m.name, [...(byName.get(m.name) || []), [d.name, value]]);
    }
  }
}

// A line's declarations of numeric constants, its code's (what a `//` comment holds declares none): a JS
// `const A = 1, B = 0x2;` (at a line's start, `export` or not, and each line it goes on to, `continued`), a Rust
// `const A: u32 = 1;` — each its name and value, digits separated or not (`1_000`).
const NUMBER = '(0x[0-9a-fA-F_]+|[0-9][0-9_]*)';
const number = (text) => Number(text.replace(/_/g, ''));
const codeOf = (line) => line.replace(/\/\/.*$/, '');
function declarations(code, rust, continued) {
  if (rust) return [...code.matchAll(new RegExp(`\\bconst ([A-Z][A-Z0-9_]*): *[a-z0-9]+ = ${NUMBER}\\s*;`, 'g'))].map((m) => [m[1], number(m[2])]);
  if (!continued && !/^\s*(export )?const [A-Z]/.test(code)) return [];
  return [...code.matchAll(new RegExp(`\\b([A-Z][A-Z0-9_]*) *= *${NUMBER}\\s*([,;]|$)`, 'g'))].map((m) => [m[1], number(m[2])]);
}

const failures = [];
for (const [dir, ext] of SOURCES) {
  for (const entry of readdirSync(dir, { recursive: true }).filter((e) => e.endsWith(ext) && !e.startsWith('generated')).sort()) {
    const path = join(dir, entry);
    // (…a JS `const` declaring past the end of its line goes on to the next: one whose code does not end in `;`)
    let continued = false;
    readFileSync(path, 'utf8').split('\n').forEach((line, i) => {
      const at = `${path}:${i + 1}`;
      const code = codeOf(line);
      const declared = declarations(code, ext === '.rs', continued);
      if (ext === '.js') continued = (continued || /^\s*(export )?const [A-Z]/.test(code)) && /,\s*$/.test(code);
      const tag = line.match(/\/\/\s*IDL: ([A-Za-z0-9]+)(?:\.([A-Z][A-Z0-9_]*))?\s*$/);
      if (tag) {
        const [, iface, only] = tag;
        if (!declared.length) failures.push(`${at}: \`IDL: ${iface}${only ? `.${only}` : ''}\` on a line that declares no constant`);
        if (only && declared.length !== 1) failures.push(`${at}: \`IDL: ${iface}.${only}\` on a line that declares ${declared.length}`);
        for (const [name, value] of declared) {
          const key = `${iface}.${only ?? name}`;
          if (!constants.has(key)) failures.push(`${at}: ${name} names ${key}, which no IDL defines`);
          else if (constants.get(key) !== value) failures.push(`${at}: ${name} is ${value}, ${key} is ${constants.get(key)}`);
        }
        return;
      }
      if (/\/\/.*\bnot IDL\b/.test(line)) return;
      for (const [name, value] of declared) {
        const same = (byName.get(name) || []).filter(([, v]) => v === value).map(([d]) => `${d}.${name}`);
        if (same.length) failures.push(`${at}: ${name} = ${value} is ${same.join(' / ')}'s — say whose (\`// IDL: …\`) or that it is none (\`// not IDL\`)`);
      }
    });
  }
}
if (failures.length) {
  console.error(`IDL constants copied by hand that are not the IDL's:\n${failures.map((f) => `  ${f}`).join('\n')}`);
  process.exit(1);
}
