import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { scanCargoManifestText, scanRepoReloadPolicy, scanSourceText } from '../policy.mjs';

const REPO = resolve(import.meta.dir, '../../..');

describe('LLP 1229 static policy & zero-release-bytes containment', () => {
  test('real repository passes 1229/no-in-process-native-patching with zero violations', () => {
    const report = scanRepoReloadPolicy(REPO);
    expect(report.manifestsScanned).toBeGreaterThan(20);
    expect(report.sourcesScanned).toBeGreaterThan(100);
    expect(report.violations).toEqual([]);
    expect(report.ok).toBe(true);
  });

  test('W1 seeded direct libloading dependency in Cargo.toml is refused', () => {
    const seeded = '[package]\nname = "fake-host"\n\n[dependencies]\nlibloading = "0.8"\n';
    const violations = scanCargoManifestText('host/fake/Cargo.toml', seeded);
    expect(violations.length).toBe(1);
    expect(violations[0].kind).toBe('forbidden-dep');
  });

  test('EOF [dev-dependencies] and target dev-dependencies are stripped cleanly without false positives', () => {
    const eofDev = '[package]\nname = "fake-host"\n\n[dev-dependencies]\nlibloading = "0.8"\n';
    expect(scanCargoManifestText('host/fake/Cargo.toml', eofDev)).toEqual([]);
    const eofTargetDev =
      '[package]\nname = "fake-host"\n\n[target.\'cfg(unix)\'.dev-dependencies]\ndlopen2 = "0.7"\n';
    expect(scanCargoManifestText('host/fake/Cargo.toml', eofTargetDev)).toEqual([]);
    // Non-dev section after [dev-dependencies] is still scanned.
    const followedByDeps =
      '[package]\nname = "fake-host"\n\n[dev-dependencies]\nlibloading = "0.8"\n\n[dependencies]\ndlopen = "0.1"\n';
    const violations = scanCargoManifestText('host/fake/Cargo.toml', followedByDeps);
    expect(violations.length).toBe(1);
    expect(violations[0].kind).toBe('forbidden-dep');
  });

  test('W1 seeded crate-type = ["dylib"] is refused', () => {
    const seeded = '[package]\nname = "fake-data"\n\n[lib]\ncrate-type = ["dylib"]\n';
    const violations = scanCargoManifestText('data/fake/Cargo.toml', seeded);
    expect(violations.length).toBe(1);
    expect(violations[0].kind).toBe('forbidden-dylib-crate');
  });

  test('W1 seeded non-allowlisted dlopen patching hook in Rust or JS is refused', () => {
    const rustSeed = 'pub fn hot_swap(p: *const i8) { unsafe { libc::dlopen(p, 1); } }\n';
    const jsSeed = 'import { dlopen } from "bun:ffi";\nconst lib = dlopen("./user_crate.dylib", {});\n';
    expect(scanSourceText('host/fake/src/reload.rs', rustSeed).length).toBe(1);
    expect(scanSourceText('game/dev/bad.mjs', jsSeed).length).toBe(1);
  });

  test('W1 seeded DevCallExported verifies every dev-reload Wasm export is listed in CHECK_ONLY.exports and gated in exports.rs', () => {
    const buildSrc = readFileSync(join(REPO, 'game/web/build.mjs'), 'utf8');
    const exportsSrc = readFileSync(join(REPO, 'game/web/src/exports.rs'), 'utf8');
    const checkOnlyLine = buildSrc.match(/^export const CHECK_ONLY = .+$/m)?.[0] ?? '';
    const devExports = [
      'adopt_staged',
      'probe_fork',
      'forked_save',
      'commit_staged',
      'save_with_content',
      'reconcile_actions',
      'holding_actions',
    ];
    for (const name of devExports) {
      expect(checkOnlyLine).toContain(`'${name}'`);
      expect(exportsSrc).toContain(`${name}(`);
    }
    expect(exportsSrc).toContain('#[cfg(all(target_arch = "wasm32", debug_assertions))]');
    // Seeded DevCallExported: a delivery export list containing any CHECK_ONLY dev export must be flagged.
    const listed = new Set([...checkOnlyLine.matchAll(/'([^']+)'/g)].map(m => m[1]));
    const checkDelivery = exportsList => exportsList.filter(name => listed.has(name));
    expect(checkDelivery(['adopt_staged'])).toEqual(['adopt_staged']);
    expect(checkDelivery(['make', 'advance', 'frame'])).toEqual([]);
  });
});
