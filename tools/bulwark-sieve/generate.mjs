// Write the Sieve script Bulwark's own generator (lib/sieve/generator.ts) makes for each case
// in fixtures.json. Needs Node 24 or newer (TypeScript type stripping, module.registerHooks)
// and a Bulwark checkout; nothing is installed.
// Usage: node tools/bulwark-sieve/generate.mjs <bulwark-checkout> <out-dir>
// Each case becomes <out-dir>/<name>.sieve; <out-dir>/cases.json lists them with their marks.
import { registerHooks } from 'node:module';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [checkout, out] = process.argv.slice(2);
if (!checkout || !out) {
  console.error('usage: node generate.mjs <bulwark-checkout> <out-dir>');
  process.exit(2);
}
const root = resolve(checkout);
const here = dirname(fileURLToPath(import.meta.url));

// Bulwark imports '@/…' (tsconfig paths) without extensions; lib/debug pulls in the app's
// settings store, so it is replaced by a silent logger. Everything else is Bulwark's own code.
const rootUrl = pathToFileURL(root + '/').href;
const silent = 'data:text/javascript,' + encodeURIComponent(
  'const n = () => {}; export const debug = { log: n, warn: n, error: n, info: n, debug: n };');
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === '@/lib/debug') return { url: silent, shortCircuit: true };
    if (specifier.startsWith('@/')) {
      const base = new URL(specifier.slice(2), rootUrl).href;
      return { url: base.endsWith('.ts') ? base : base + '.ts', shortCircuit: true };
    }
    // Relative imports carry no extension either (since 1.23.0).
    if (/^\.\.?\//.test(specifier) && !/\.(ts|js|mjs|json)$/.test(specifier) && context.parentURL?.startsWith(rootUrl)) {
      return { url: new URL(specifier + '.ts', context.parentURL).href, shortCircuit: true };
    }
    return next(specifier, context);
  },
});

const generator = await import(pathToFileURL(join(root, 'lib/sieve/generator.ts')).href);
const fixtures = JSON.parse(readFileSync(join(here, 'fixtures.json'), 'utf8'));
mkdirSync(out, { recursive: true });
const listed = [];
for (const c of fixtures.cases) {
  const options = { extensions: fixtures.extensions, ...(c.options ?? {}) };
  const script = generator.generateScript(c.rules ?? [], c.vacation, options);
  writeFileSync(join(out, `${c.name}.sieve`), script);
  listed.push({ name: c.name, knownFailure: c.knownFailure ?? null });
  console.log(`${c.name}.sieve (${script.length} bytes)`);
}
writeFileSync(join(out, 'cases.json'), JSON.stringify({ extensions: fixtures.extensions, cases: listed }, null, 2) + '\n');
