import { describe, expect, test } from 'bun:test';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { copyPackageWebAssets } from './package-assets.mjs';

describe('copyPackageWebAssets (LLP 1203 D3)', () => {
  test('emits zero files when no dependency declares web.assets', () => {
    const dir = mkdtempSync(join(tmpdir(), 'exact-pkg-assets-none-'));
    try {
      const out = join(dir, 'out');
      writeFileSync(join(dir, 'package.json'), JSON.stringify({ name: 'plain', dependencies: {} }));
      expect(copyPackageWebAssets(dir, out)).toEqual([]);
      expect(existsSync(out)).toBe(false);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test('publishes declared web.assets under assets/<pkg>/<relpath> and refuses traversal or symlinks', () => {
    const dir = mkdtempSync(join(tmpdir(), 'exact-pkg-assets-ok-'));
    try {
      const pkg = join(dir, 'node_modules', 'demo-store');
      mkdirSync(join(pkg, 'assets'), { recursive: true });
      writeFileSync(join(pkg, 'package.json'), JSON.stringify({ name: 'demo-store', version: '1.0.0' }));
      writeFileSync(join(pkg, 'exact.json'), JSON.stringify({ web: { assets: ['assets/engine.wasm'] } }));
      writeFileSync(join(pkg, 'assets', 'engine.wasm'), 'wasm-bytes');
      writeFileSync(join(dir, 'package.json'), JSON.stringify({ name: 'app', dependencies: { 'demo-store': '1.0.0' } }));

      const out = join(dir, 'out');
      const published = copyPackageWebAssets(dir, out);
      expect(published).toEqual(['assets/demo-store/assets/engine.wasm']);
      expect(readFileSync(join(out, 'assets/demo-store/assets/engine.wasm'), 'utf8')).toBe('wasm-bytes');

      // Traversal refused
      writeFileSync(join(pkg, 'exact.json'), JSON.stringify({ web: { assets: ['../escape.wasm'] } }));
      expect(() => copyPackageWebAssets(dir, out)).toThrow('bake-web-asset-path');

      // Symlink refused
      symlinkSync(join(pkg, 'assets', 'engine.wasm'), join(pkg, 'assets', 'link.wasm'));
      writeFileSync(join(pkg, 'exact.json'), JSON.stringify({ web: { assets: ['assets/link.wasm'] } }));
      expect(() => copyPackageWebAssets(dir, out)).toThrow('bake-web-asset-symlink');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
