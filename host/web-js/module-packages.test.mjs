import { expect, test } from 'bun:test';
import { createHash } from 'node:crypto';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readManifest } from '../../tools/browser/app.mjs';
import { packageConfig, webImplementations } from './module-packages.mjs';

test('the browser selects a generated manifest only with a matching authored stamp', () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-manifest-'));
  try {
    mkdirSync(join(app, '.shells'));
    const authored = JSON.stringify({ app: { id: 'example.hello', name: 'Authored' } });
    const path = join(app, 'app.json');
    const stamp = join(app, '.shells/app-source.sha256');
    writeFileSync(path, authored);
    writeFileSync(join(app, '.shells/app.json'), JSON.stringify({ app: { id: 'example.hello', name: 'Generated' } }));
    expect(readManifest(app, 'fixture').name).toBe('Authored');
    writeFileSync(stamp, createHash('sha256').update(authored).digest('hex') + '\n');
    expect(readManifest(app, 'fixture').name).toBe('Generated');
    writeFileSync(path, authored.replace('Authored', 'Edited'));
    expect(readManifest(app, 'fixture').name).toBe('Edited');
    rmSync(path);
    expect(readManifest(app, 'fixture').name).toBe('fixture');
    writeFileSync(stamp, 'none\n');
    expect(readManifest(app, 'fixture').name).toBe('Generated');
    rmSync(join(app, '.shells'), { recursive: true });
    writeFileSync(join(app, '.shells'), 'A file is no manifest directory');
    expect(readManifest(app, 'fixture').name).toBe('fixture');
  } finally {
    rmSync(app, { recursive: true, force: true });
  }
});

test('schema and independent web manifest findings are collected together', () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-manifest-errors-'));
  try {
    writeFileSync(join(app, 'app.json'), JSON.stringify({
      app: { id: 'example.errors', name: 'Errors' },
      pakcages: [],
      host: { web: { head: [{ meta: { text: 'No contents' } }], csp: { 'script-src': 'a;b' } } },
      icons: [null, { src: 'assets/missing.svg' }],
      share_target: { action: '/share', params: { title: 'dup', text: 'dup' } },
      protocol_handlers: [null, { protocol: 'https', url: '/open?url=%s' }],
    }));
    let message;
    try { readManifest(app, 'fixture'); } catch (error) { message = error.message; }
    for (const finding of ['pakcages', 'a meta has no content', 'holds a comma, a semicolon',
      'assets/missing.svg does not exist', 'the parameter dup is named twice', 'http and https come together']) {
      expect(message).toContain(finding);
    }
  } finally {
    rmSync(app, { recursive: true, force: true });
  }
});

test('web package binding and settings follow the selected interface record', () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-web-selection-'));
  try {
    const root = join(app, 'selected');
    const web = join(root, 'web');
    mkdirSync(web, { recursive: true });
    const implementation = {
      kind: 'implementation', implements: '@fixture/maps@1.x', targets: ['web'],
      sources: { javascript: ['selected.js'] },
    };
    const installed = join(app, 'node_modules/@fixture/maps');
    mkdirSync(installed, { recursive: true });
    writeFileSync(join(installed, 'package.json'), JSON.stringify({ exports: './exact.json' }));
    writeFileSync(join(installed, 'exact.json'), JSON.stringify({ kind: 'interface', config: { web: { tiles: { type: 'number' } } } }));
    writeFileSync(join(app, 'app.json'), JSON.stringify({ packages: { '@fixture/maps': { web: { tiles: 'different' } } } }));
    const bindings = { maps: { name: '@fixture/maps', root, version: '1.0.0',
      provider: { name: '@fixture/maps/web', file: join(web, 'exact.json'), declaration: implementation },
      declaration: { config: { web: { tiles: { type: 'string', required: true } } } },
      settings: { tiles: 'admitted' } } };
    expect(() => webImplementations(bindings)).toThrow('bake-implementation-missing');
    writeFileSync(join(web, 'selected.js'), 'export const implementation = {};\n');
    expect(webImplementations(bindings).get('maps')).toBe(join(web, 'selected.js'));
    expect(packageConfig(bindings).get('maps')).toEqual({ tiles: 'admitted' });
    expect(webImplementations({}).size).toBe(0);
  } finally {
    rmSync(app, { recursive: true, force: true });
  }
});
