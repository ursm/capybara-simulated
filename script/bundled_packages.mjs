// The third-party packages a bundle the gem ships is made of, recorded as its build makes it: every package an input
// of esbuild's metafile lies in — what the bundle holds of node_modules, the packages they pull in included, and nothing
// a build only runs (esbuild, acorn) — each with its version, its declared license, where its source is had, and the
// license texts it ships. script/third_party_notices.rb writes THIRD_PARTY_NOTICES.md's JavaScript section from these
// records, committed under script/third_party_notices/js/, so that it reads no node_modules (CI's `install` job has
// none); the `bundles` job rebuilds them with the bundles and fails on one that changed.
//
//   recordBundledPackages(metafile, 'vendor/js/vendor.bundle.js')   // after esbuild.build({ metafile: true, … })

import { readFileSync, readdirSync, writeFileSync, mkdirSync, statSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const RECORDS = join(ROOT, 'script', 'third_party_notices', 'js');
const LICENSE_FILE = /^(?:licen[cs]e|copying|copyright|notice|unlicense)/i;

// An input's package: the directory after its last `node_modules/` (a scope and its name, for a scoped one).
const PACKAGE_DIR = /^(.*node_modules\/(?:@[^/]+\/)?[^/]+)\//;

export function recordBundledPackages(metafile, bundle) {
  const dirs = new Set();
  for (const input of Object.keys(metafile.inputs)) {
    const match = PACKAGE_DIR.exec(input);
    if (match) dirs.add(join(ROOT, match[1]));
  }
  const packages = [...dirs].map(describe).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  mkdirSync(RECORDS, { recursive: true });
  const record = join(RECORDS, `${basename(bundle, '.js')}.json`);
  writeFileSync(record, `${JSON.stringify({ bundle, packages }, null, 2)}\n`);
}

function describe(dir) {
  const manifest = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  if (typeof manifest.license !== 'string') throw new Error(`${manifest.name}: no license declared`);
  const texts = readdirSync(dir)
    .filter((f) => LICENSE_FILE.test(f) && statSync(join(dir, f)).isFile())
    .sort()
    .map((f) => readFileSync(join(dir, f), 'utf8').trim());
  if (texts.length === 0) throw new Error(`${manifest.name}: ships no license file`);
  return { name: manifest.name, version: manifest.version, license: manifest.license, source: source(manifest), texts };
}

// Its repository, as a URL a reader can open (`git+https://…/x.git` → `https://…/x`); npm's page for it, where it names
// none, or one of another form (`github:user/repo`, `git@host:…`).
function source(manifest) {
  const repository = typeof manifest.repository === 'string' ? manifest.repository : manifest.repository?.url;
  const url = repository?.replace(/^git\+/, '').replace(/\.git$/, '');
  return url?.startsWith('https://') ? url : `https://www.npmjs.com/package/${manifest.name}`;
}
