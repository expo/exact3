// Follow the game scripts named by each row, including page builders and shell delegates.
import assert from 'node:assert/strict';
import { test } from 'bun:test';
import './optional-legs.test.mjs';
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';

const root = resolve(import.meta.dir, '../../..');
const platform = 'bun game/scripts/optimizer.mjs --check-platform';
const prepare = 'bun game/scripts/optimizer.mjs --install';
const unitDir = join(root, 'loop/tables/units');
const scanner = new Bun.Transpiler({ loader: 'js' });

function optimizes(command) {
  const seen = new Set();
  function script(file) {
    if (seen.has(file) || !existsSync(file)) return false;
    if (statSync(file).isDirectory()) {
      return [...new Bun.Glob('**/*.test.mjs').scanSync(file)].some(path => script(join(file, path)));
    }
    seen.add(file);
    const contents = readFileSync(file, 'utf8').replace(/^#![^\n]*\n/, '');
    const source = contents.replace(/^\s*(?:\/\/|# ).*$/gm, '');
    if (file.endsWith('.mjs')) {
      if (/\boptimizeWasm\s*\(/.test(source)) return true;
      for (const { path } of scanner.scanImports(contents)) {
        if (!path.startsWith('.')) continue;
        // A caller that imports only the page server or assertions never builds a page.
        if (path.endsWith('/build.mjs') && !source.split('\n').some(line => /\bbuild\s*\(/.test(line) && !line.includes("'--development'"))) continue;
        if (path.endsWith('/join-delivery.mjs') && !/\bdelivery\s*\(/.test(source)) continue;
        if (script(resolve(dirname(file), path))) return true;
      }
      for (const match of source.matchAll(/(?:\b(?:run|spawn|spawnSync)\(\s*|=\s*)\[\s*(?:process\.execPath|['"]bun['"])\s*,\s*['"](game\/[^'"]+\.mjs)['"]([^\n]*)/g)) {
        if (match[1] === 'game/web/build.mjs' && match[2].includes("'--development'")) continue;
        if (script(join(root, match[1]))) return true;
      }
    } else {
      if (/\bbun\s+[^\s]*optimizer\.mjs/.test(source)) return true;
      for (const match of source.matchAll(/(?:exec|bun)\s+"\$root\/(scripts\/[^"]+)"/g)) {
        if (script(join(root, 'game', match[1]))) return true;
      }
    }
    return false;
  }
  return [...command.matchAll(/\b(game\/[\w./-]+)/g)].some(([, path]) => {
    if (path.endsWith('Cargo.toml')) return false;
    return script(join(root, path));
  });
}

function missing(rows) {
  return rows.filter(([, row]) => optimizes(row.check) && row.prepare !== prepare).map(([name]) => name);
}

test('each engine check that optimizes Wasm prepares the pinned optimizer', () => {
  const rows = readdirSync(unitDir).filter(name => /^engine-game-.*\.toml$/.test(name))
    .map(name => [name, Bun.TOML.parse(readFileSync(join(unitDir, name), 'utf8'))]);
  assert.deepEqual(missing(rows), []);
  assert.deepEqual(rows.filter(([, row]) => row.prepare === prepare && !row.requires?.includes(platform)).map(([name]) => name), []);
  const seed = 'engine-game-lantern-field-digest.toml';
  assert.deepEqual(missing(rows.map(([name, row]) => [name, name === seed ? { ...row, prepare: undefined } : row])), [seed]);
});

test('the full workspace check can run the Wasm delivery tests in scene-text', () => {
  const row = Bun.TOML.parse(readFileSync(join(unitDir, 'engine-game-check-hourly.toml'), 'utf8'));
  assert(row.requires?.includes('rustup target list --installed | grep -Fxq wasm32-unknown-unknown'));
});
