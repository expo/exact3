import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { copyFile, mkdir, mkdtemp, readdir, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import { test } from 'bun:test';
import { checkInstallation, defaultRoot, hostPlatform, install, installation, pinned, PLATFORMS, Refusal, validatorLine } from './vulkan-environment.mjs';

const SCRIPT = 'gpu/scripts/vulkan-environment.mjs';
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const UNITS = 'loop/tables/units';
const literal = text => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
/** The validator version lines a row's requirements accept, with the bracketed dot read as a dot. */
const rowLines = text => (Bun.TOML.parse(text).requires ?? []).flatMap(line => [...line.matchAll(/grep -q '\^(SPIRV-Tools [^']*)'/g)].map(found => found[1].replaceAll('[.]', '.')));
/** A row that states a different validator version from the bake. */
const disagrees = (text, line) => rowLines(text).some(stated => stated !== line);

test('spirv-val is pinned at the version the bake checks and every row requires', () => {
  const line = validatorLine();
  assert.match(line, /^SPIRV-Tools v\d+\.\d+ $/);
  const version = line.slice('SPIRV-Tools v'.length, -1);
  for (const [platform, packages] of Object.entries(PLATFORMS)) {
    const validator = packages.find(row => Object.keys(row.files).includes('bin/spirv-val'));
    assert.match(validator.version, new RegExp(`^${version.replace('.', '\\.')}[~-]`), `${platform} pins spirv-val ${validator.version}, not the bake's ${version}`);
  }
  const rows = readdirSync(UNITS).map(name => [name, readFileSync(join(UNITS, name), 'utf8')]).filter(([, text]) => rowLines(text).length);
  assert(rows.length >= 6, `only ${rows.length} rows state the validator's version`);
  for (const [name, text] of rows) assert(!disagrees(text, line), `${name} requires another spirv-val than the bake's "${line}"`);
  // Seeded: a row or a bake that states another version is seen.
  const [, text] = rows[0];
  assert(disagrees(text.replace('v2025[.]1 ', 'v2025[.]2 '), line));
  assert.equal(validatorLine('starts_with(b"SPIRV-Tools v2025.2 ")'), 'SPIRV-Tools v2025.2 ');
  assert.throws(() => validatorLine('starts_with(b"SPIRV v2025.1 ")'), /states no spirv-val version line/);
});

test('an unsupported platform is refused in one line naming the fix', () => {
  if (`${process.platform}-${process.arch}` === 'linux-x64') {
    assert.equal(hostPlatform(() => 'NAME="Ubuntu"\nID=ubuntu\nVERSION_ID="24.04"\n'), 'linux-x64-ubuntu-24.04');
    assert.equal(hostPlatform(() => 'ID=debian\nVERSION_ID="12"\n'), 'linux-x64-debian-12');
    assert.equal(hostPlatform(() => assert.fail('no os-release')), 'linux-x64-unknown-unknown');
  }
  assert.throws(() => pinned('linux-x64-debian-12'), error => error instanceof Refusal && /^no pinned Vulkan environment for linux-x64-debian-12; fix: run it on linux-x64-ubuntu-24.04, or add/.test(error.message));
  assert.throws(() => pinned('darwin-arm64'), /no pinned Vulkan environment for darwin-arm64/);
});

test('the command refuses an absent installation or an unpinned platform in one line, and names the variables the rows read', async () => {
  const root = await mkdtemp(join(tmpdir(), 'vulkan-absent-'));
  try {
    const run = Bun.spawnSync([process.execPath, SCRIPT, '--check', '--dir', root]);
    const stderr = run.stderr.toString();
    assert.equal(run.exitCode, 1, stderr);
    assert.equal(run.stdout.toString(), '');
    assert.equal(stderr.trim().split('\n').length, 1, stderr);
    if (PLATFORMS[hostPlatform()]) assert.match(stderr, new RegExp(`^vulkan-environment: no Vulkan environment is installed at ${literal(root)}/[0-9a-f]{16}; fix: bun ${SCRIPT} --dir ${literal(root)}\\n$`));
    else assert.match(stderr, /^vulkan-environment: no pinned Vulkan environment for /);
    assert.deepEqual(await readdir(root), [], '--check wrote into the directory it checked');
    assert.equal(Bun.spawnSync([process.execPath, SCRIPT, '--dir']).stderr.toString(), `vulkan-environment: usage: bun ${SCRIPT} [--dir <directory>] [--check]\n`);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

/** A pinned set of two small files and the installation that holds it. */
async function fakeInstallation(root) {
  const files = { 'bin/tool': 'the tool\n', 'lib/libtool.so': 'the library\n' };
  const packages = [{ name: 'tool', version: '1', pool: 'pool/t', bytes: 3, sha256: sha256('deb'), files: Object.fromEntries(Object.entries(files).map(([kept, text]) => [kept, [`./usr/${kept}`, sha256(text)]])) }];
  const dir = installation(root, packages);
  for (const [kept, text] of Object.entries(files)) {
    await mkdir(dirname(join(dir, kept)), { recursive: true });
    await writeFile(join(dir, kept), text);
  }
  return { packages, dir };
}

test('the check refuses a changed, a missing and an added file, and an installation that holds is neither fetched nor written', async () => {
  const root = await mkdtemp(join(tmpdir(), 'vulkan-pins-'));
  const fix = 'install it';
  try {
    const { packages, dir } = await fakeInstallation(root);
    await checkInstallation(dir, packages, fix);
    const noFetch = () => assert.fail('fetched over an installation that holds');
    assert.deepEqual(await install(root, packages, { fetched: noFetch, tools: () => {} }), { dir, fetched: [] });
    assert.deepEqual(await readdir(root), [basename(dir)], 'the installer wrote beside an installation that holds');
    // Seeded: one changed byte, a missing file and an added library are each refused, by name.
    await writeFile(join(dir, 'bin/tool'), 'the tooL\n');
    await assert.rejects(checkInstallation(dir, packages, fix), new RegExp(`${literal(dir)}/bin/tool is not the pinned file \\(SHA-256 ${sha256('the tooL\n')}, pinned ${sha256('the tool\n')}\\); fix: install it$`));
    await rm(join(dir, 'bin/tool'));
    await assert.rejects(checkInstallation(dir, packages, fix), /bin\/tool is missing; fix: install it/);
    await writeFile(join(dir, 'bin/tool'), 'the tool\n');
    await writeFile(join(dir, 'lib/libc.so.6'), '');
    await assert.rejects(checkInstallation(dir, packages, fix), /lib\/libc\.so\.6 is not a pinned file/);
    // A package that is not the pinned one is refused before it is unpacked, and nothing is left beside the installation.
    let asked = 0;
    const wrong = async url => (asked++, assert.equal(url, 'http://archive.ubuntu.com/ubuntu/pool/t/tool_1_amd64.deb'), new Response('bed'));
    await assert.rejects(install(root, packages, { fetched: wrong, tools: () => {} }), /tool_1_amd64\.deb is not the pinned package \(3 bytes, SHA-256 [0-9a-f]{64}\); fix: do not unpack it/);
    assert.equal(asked, 1);
    assert.deepEqual(await readdir(root), [basename(dir)]);
    await assert.rejects(checkInstallation(dir, packages, fix), /libc\.so\.6 is not a pinned file/);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

const real = PLATFORMS[hostPlatform()] && installation(defaultRoot(), PLATFORMS[hostPlatform()]);

test.skipIf(!real || !existsSync(real))('the installed environment holds, and a copy with one changed file fails the command', async () => {
  const held = Bun.spawnSync([process.execPath, SCRIPT, '--check']);
  assert.equal(held.exitCode, 0, held.stderr.toString());
  assert.match(held.stdout.toString(), /^export VK_DRIVER_FILES=.*\nexport VK_LAYER_PATH=.*\nexport LD_LIBRARY_PATH=.*\nexport PATH=.*\nexport EXACT_SPIRV_VAL=.*\nexport MESA_SHADER_CACHE_DISABLE=true$/m);
  const root = await mkdtemp(join(tmpdir(), 'vulkan-changed-'));
  try {
    const copy = join(root, basename(real));
    const packages = PLATFORMS[hostPlatform()];
    for (const kept of packages.flatMap(row => Object.keys(row.files))) {
      await mkdir(dirname(join(copy, kept)), { recursive: true });
      if (kept === 'icd.d/lvp_icd.json') await copyFile(join(real, kept), join(copy, kept));
      else await symlink(join(real, kept), join(copy, kept));
    }
    const copied = Bun.spawnSync([process.execPath, SCRIPT, '--check', '--dir', root]);
    assert.equal(copied.exitCode, 0, copied.stderr.toString());
    // Seeded: the driver manifest names another library.
    await writeFile(join(copy, 'icd.d/lvp_icd.json'), readFileSync(join(real, 'icd.d/lvp_icd.json'), 'utf8').replace('libvulkan_lvp.so', '/usr/lib/x86_64-linux-gnu/libvulkan_lvp.so'));
    const changed = Bun.spawnSync([process.execPath, SCRIPT, '--check', '--dir', root]);
    assert.equal(changed.exitCode, 1);
    assert.match(changed.stderr.toString(), /^vulkan-environment: .*\/icd\.d\/lvp_icd\.json is not the pinned file .*; fix: bun gpu\/scripts\/vulkan-environment\.mjs --dir /);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
