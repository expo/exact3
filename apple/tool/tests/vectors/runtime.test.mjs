import { test, expect } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { requireRuntime, platformRuntime, deviceTypes, pixelDevices } from './runtime.mjs';
import pin from '../../simulator-pin.json';

const types = deviceTypes.map(identifier => ({ identifier }));
const available = {
  identifier: pin.runtime, isAvailable: true, supportedDeviceTypes: types,
};

test('the pinned runtime supports both pixel scales', () => {
  expect(pixelDevices.map(([scale]) => scale)).toEqual([2, 3]);
  expect(requireRuntime({ runtimes: [
    { ...available, identifier: 'another-runtime' },
    available,
  ], devicetypes: types })).toBe(available);
  for (const runtimes of [[], [{ ...available, isAvailable: false }]]) {
    expect(() => requireRuntime({ runtimes, devicetypes: types })).toThrow(pin.runtime);
  }
  expect(() => requireRuntime({
    runtimes: [{ ...available, supportedDeviceTypes: types.slice(0, 1) }],
    devicetypes: types,
  })).toThrow(pin.device_type);
});

test('the installed simulator meets the pin', () => {
  expect(platformRuntime().identifier).toBe(pin.runtime);
});

test('discovery stops before first-launch setup and the pixel entry refuses a missing pin', () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'vectors-runtime-'));
  try {
    writeFileSync(resolve(dir, 'xcodebuild'), '#!/bin/sh\n[ "$*" = "-checkFirstLaunchStatus" ] || exit 77\nexit "$XCODE_SETUP_STATUS"\n', { mode: 0o755 });
    writeFileSync(resolve(dir, 'xcrun'), '#!/bin/sh\necho called > "$0.called"\nexit 77\n', { mode: 0o755 });
    const env = { ...process.env, PATH: `${dir}:${process.env.PATH}`, XCODE_SETUP_STATUS: '69' };
    const pending = spawnSync(process.execPath, [resolve(import.meta.dir, 'runtime.mjs')], { env, encoding: 'utf8' });
    expect(pending.status).toBe(1);
    expect(existsSync(resolve(dir, 'xcrun.called'))).toBe(false);
    expect(pending.stderr).toContain('xcodebuild -runFirstLaunch');

    env.XCODE_SETUP_STATUS = '0';
    writeFileSync(resolve(dir, 'xcrun.json'), JSON.stringify({ runtimes: [], devicetypes: types }));
    writeFileSync(resolve(dir, 'xcrun'), '#!/bin/sh\nif [ "$*" = "simctl list devicetypes runtimes -j" ]; then cat "$0.json"; else echo called > "$0.called"; exit 77; fi\n', { mode: 0o755 });
    writeFileSync(resolve(dir, 'cargo'), '#!/bin/sh\necho called > "$0.called"\nexit 77\n', { mode: 0o755 });
    for (const entry of ['pixels.mjs', 'argument-pixels.mjs']) {
      const result = spawnSync(process.execPath, [resolve(import.meta.dir, entry)], { env, encoding: 'utf8' });
      expect(result.status).toBe(1);
      expect(existsSync(resolve(dir, 'cargo.called'))).toBe(false);
      expect(existsSync(resolve(dir, 'xcrun.called'))).toBe(false);
      expect(result.stderr).toContain(`requires ${pin.runtime}`);
      expect(result.stderr).toContain('install it in Xcode');
    }
    writeFileSync(resolve(dir, 'xcrun.json'), JSON.stringify({ runtimes: [available], devicetypes: types }));
    const ready = spawnSync(process.execPath, [resolve(import.meta.dir, 'runtime.mjs')], { env });
    expect(ready.status).toBe(0);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
