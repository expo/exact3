import { test, expect } from 'bun:test';
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { spawnSync } from 'node:child_process';

test('Bun discovers only the source test when target contains copies', () => {
  const root = mkdtempSync(join(tmpdir(), 'loop-bun-'));
  try {
    expect(spawnSync('git', ['init', '--quiet'], { cwd: root }).status).toBe(0);
    writeFileSync(join(root, '.gitignore'), 'target/\n');
    const file = 'web/tests/fixture.test.mjs';
    const paths = [file, `target/toolchain-seeds/src/${file}`, `target/hourly/row/checkout/${file}`];
    for (const path of paths) {
      mkdirSync(dirname(join(root, path)), { recursive: true });
      writeFileSync(
        join(root, path),
        `import { test } from 'bun:test';
import { relative } from 'node:path';
test('fixture', () => console.log('fixture ran: ' + relative(process.cwd(), import.meta.path)));
`,
      );
    }
    const run = () => {
      const result = spawnSync(process.execPath, ['test', file], { cwd: root, encoding: 'utf8' });
      expect(result.status, result.stderr).toBe(0);
      const marker = 'fixture ran: ';
      return result.stdout.split('\n').filter(line => line.startsWith(marker))
        .map(line => line.slice(marker.length)).sort();
    };
    expect(run()).toEqual([...paths].sort());
    writeFileSync(join(root, 'bunfig.toml'), readFileSync(join(import.meta.dir, '../../bunfig.toml')));
    expect(run()).toEqual([file]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('tool paths name real Cargo artifacts and refuse stale declared tools', () => {
  const root = mkdtempSync(join(tmpdir(), 'loop-tools-'));
  try {
    mkdirSync(join(root, 'src'));
    writeFileSync(join(root, 'Cargo.toml'), '[package]\nname="fixture-tool"\nversion="0.0.0"\nedition="2021"\n[workspace]\n');
    writeFileSync(join(root, 'src/main.rs'), 'fn main() { println!("tool works"); }\n');
    const script = `import {tool} from ${JSON.stringify(import.meta.dir + '/../../tools/browser/paths.mjs')}; console.log(tool(${JSON.stringify(root)},'fixture-tool'));`;
    const env = { ...process.env, CARGO_TARGET_DIR: join(root, 'private-build') };
    delete env.EXACT_TEST_TOOLS;
    const built = spawnSync(process.execPath, ['-e', script], { env, encoding: 'utf8' });
    expect(built.status, built.stderr).toBe(0);
    const path = built.stdout.trim();
    expect(path.startsWith(env.CARGO_TARGET_DIR)).toBe(true);
    expect(spawnSync(path, [], { encoding: 'utf8' }).stdout).toBe('tool works\n');
    const supplied = spawnSync(process.execPath, ['-e', script], { env: { ...env, EXACT_TEST_TOOLS: JSON.stringify({ 'CARGO_BIN_EXE_fixture-tool': path }) }, encoding: 'utf8' });
    const toolOutput = child => child.status === 0
      ? spawnSync(child.stdout.trim(), [], { encoding: 'utf8' }).stdout
      : null;
    const accepts = child => toolOutput(child) === 'tool works\n';
    expect(accepts(supplied), supplied.stderr).toBe(true);
    const stale = spawnSync(process.execPath, ['-e', script], { env: { ...env, EXACT_TEST_TOOLS: JSON.stringify({ 'CARGO_BIN_EXE_fixture-tool': join(root, 'missing') }) }, encoding: 'utf8' });
    expect(stale.status).not.toBe(0);
    expect(stale.stderr).toContain('tool fixture-tool is missing; run cargo build -p fixture-tool --bin fixture-tool');

    const old = join(root, 'old-web-compiler');
    writeFileSync(old, '#!/bin/sh\nprintf "older compiler\\n"\n', { mode: 0o700 });
    writeFileSync(old + '.d', `${old}: ${join(root, 'Cargo.toml')}\n`);
    const wrong = spawnSync(process.execPath, ['-e', script], { env: { ...env, EXACT_TEST_TOOLS: JSON.stringify({ 'CARGO_BIN_EXE_fixture-tool': old }) }, encoding: 'utf8' });
    expect(toolOutput(wrong)).toBe('older compiler\n');
    expect(accepts(wrong)).toBe(false);
  } finally { rmSync(root, { recursive: true, force: true }); }
});
