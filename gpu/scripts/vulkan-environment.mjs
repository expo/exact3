// Installs the Vulkan environment the GPU rows require on a Linux host, in user space: the
// loader, the software rasterizer driver and its manifest, the Khronos validation layer and
// its manifest, vulkaninfo, and spirv-val at the version the bake requires.
//
//   bun gpu/scripts/vulkan-environment.mjs [--dir <directory>] [--check]
//
// The platform's prebuilt packages come from its archive, each held to its pinned size and
// SHA-256 before anything is unpacked; only the files the rows run from are kept, each held
// to its own SHA-256. stdout is the shell environment the rows need. `--check` holds an
// installation to the pins without changing it.
import { assertBunVersion } from '../../game/web/bun-pin.mjs';
assertBunVersion();
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { chmod, copyFile, mkdir, mkdtemp, readdir, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

const USAGE = 'usage: bun gpu/scripts/vulkan-environment.mjs [--dir <directory>] [--check]';
const ARCHIVE = 'http://archive.ubuntu.com/ubuntu';
const LIB = './usr/lib/x86_64-linux-gnu';

export class Refusal extends Error {}
const refuse = message => {
  throw new Refusal(message);
};
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

/** spirv-val's version line, read from the bake's own check of it: the one pin of that version. */
export function validatorLine(bake = readFileSync(new URL('../bake/src/vulkan.rs', import.meta.url), 'utf8')) {
  const line = bake.match(/starts_with\(b"(SPIRV-Tools v[^"]+)"\)/)?.[1];
  return line ?? refuse('gpu/bake/src/vulkan.rs states no spirv-val version line; fix: keep the version check in SpirvValidator::open');
}

// A platform's row is the packages its archive publishes, with the size and SHA-256 its
// signed index states for each, and the SHA-256 of each file kept, by the name it is kept
// under. A platform gains a row from its archive's index and the files of the unpacked
// packages. Both manifests name their library by file name, so the loader finds the kept
// libraries through LD_LIBRARY_PATH, as it finds the kept loader.
export const PLATFORMS = {
  'linux-x64-ubuntu-24.04': [
    {
      name: 'libvulkan1',
      version: '1.3.275.0-1build1',
      pool: 'pool/main/v/vulkan-loader',
      bytes: 142010,
      sha256: 'ccf4fe8f4461442f27ea2494c7ae650b60bd396fec2688b0c44a27d66a222f74',
      files: { 'lib/libvulkan.so.1': [`${LIB}/libvulkan.so.1.3.275`, 'e833b010f814b72c6aca0300c8b5f19b6106ffa06c24ddc95a293970c7d6058e'] },
    },
    {
      name: 'mesa-vulkan-drivers',
      version: '25.2.8-0ubuntu0.24.04.5',
      pool: 'pool/main/m/mesa',
      bytes: 17498308,
      sha256: '899f3708357e1cec871de41f34ab62303ea003f1fff2a41999b792af5e09e065',
      files: {
        'lib/libvulkan_lvp.so': [`${LIB}/libvulkan_lvp.so`, 'bd9a708b927aff0b327725af4816c54c53107017e443c72de26e65c310ec67ca'],
        'icd.d/lvp_icd.json': ['./usr/share/vulkan/icd.d/lvp_icd.json', '70d49f7fd41a7593a4e283543ed4855c139c700e5c1b31792f56e9576ede2398'],
      },
    },
    {
      // The driver's code generator: the driver's output is the output of this exact build.
      name: 'libllvm20',
      version: '1:20.1.2-0ubuntu1~24.04.3',
      pool: 'pool/main/l/llvm-toolchain-20',
      bytes: 30574382,
      sha256: 'f018e71c72c7a4742fb1aff9dc98b45586f42e6ea464d4918af7e3772b7f0658',
      files: { 'lib/libLLVM.so.20.1': [`${LIB}/libLLVM.so.20.1`, '4b93481bd1c9d42c0951275dd275d4a9d30db78c309ae2cc0405669bc6dbbf8a'] },
    },
    {
      name: 'vulkan-validationlayers',
      version: '1.3.275.0-1',
      pool: 'pool/universe/v/vulkan-validationlayers',
      bytes: 7593630,
      sha256: '3f5e9b53fbaabe32d770d3608912c04a33b8683385df9a5472fe062c16850746',
      files: {
        'lib/libVkLayer_khronos_validation.so': [`${LIB}/libVkLayer_khronos_validation.so`, '1d486283e4ceb342ef7931f97782f03b95a9fad379da638537ea24527780a287'],
        'explicit_layer.d/VkLayer_khronos_validation.json': ['./usr/share/vulkan/explicit_layer.d/VkLayer_khronos_validation.json', '1c3625d8a05576ea7470377ada95825d80c09ed6a9e25128b9d9d7901144f50c'],
      },
    },
    {
      name: 'vulkan-tools',
      version: '1.3.275.0+dfsg1-1',
      pool: 'pool/universe/v/vulkan-tools',
      bytes: 298102,
      sha256: '994e429b5a4550b46c5bd9a938af1f60c4aa4890e08f661603b9518a8df824d1',
      files: { 'bin/vulkaninfo': ['./usr/bin/vulkaninfo', 'f850851cd176c646851f42287902d5ee737849f275c1a64cb319b4985bdfbb4c'] },
    },
    {
      name: 'spirv-tools',
      version: '2025.1~rc1-1~ubuntu0.24.04.2',
      pool: 'pool/universe/s/spirv-tools',
      bytes: 4410456,
      sha256: '529e396c337d15beb8ed0f03fcbeb2a066e5a818e032e197b6ef2d3328dc7ae9',
      files: { 'bin/spirv-val': ['./usr/bin/spirv-val', '20c5998a46f02310f56bf11be238c34d374bb50104b7ccf85bb909f9da883ff9'] },
    },
  ],
};

export const packageFile = ({ name, version }) => `${name}_${version.replace(/^\d+:/, '')}_amd64.deb`;

/** The host's key in PLATFORMS: system and processor, and on Linux the distribution and its release. */
export function hostPlatform(osRelease = () => readFileSync('/etc/os-release', 'utf8')) {
  const host = `${process.platform}-${process.arch}`;
  if (host !== 'linux-x64') return host;
  let text = '';
  try {
    text = osRelease();
  } catch {}
  const field = key => text.match(new RegExp(`^${key}="?([^"\\n]*)"?$`, 'm'))?.[1] ?? 'unknown';
  return `${host}-${field('ID')}-${field('VERSION_ID')}`;
}

export function pinned(platform) {
  return PLATFORMS[platform] ?? refuse(`no pinned Vulkan environment for ${platform}; fix: run it on ${Object.keys(PLATFORMS).join(' or ')}, or add the platform's packages to PLATFORMS in gpu/scripts/vulkan-environment.mjs`);
}

export const defaultRoot = () => join(homedir(), '.cache/exact3/vulkan');
/** Where a set of pins is installed under the caller's directory: changed pins install beside, never over, a set a build may be using. */
export const installation = (root, packages) => join(root, sha256(JSON.stringify(packages)).slice(0, 16));
const fixFor = root => `bun gpu/scripts/vulkan-environment.mjs --dir ${quote(root)}`;
const quote = value => (/^[\w@%+=:,./-]+$/.test(value) ? value : `'${value.replaceAll("'", `'\\''`)}'`);

/** The variables the rows read, as shell lines; the library and program paths come before the caller's. */
export function environment(dir) {
  return [
    `export VK_DRIVER_FILES=${quote(join(dir, 'icd.d/lvp_icd.json'))}`,
    `export VK_LAYER_PATH=${quote(join(dir, 'explicit_layer.d'))}`,
    `export LD_LIBRARY_PATH=${quote(join(dir, 'lib'))}"\${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"`,
    `export PATH=${quote(join(dir, 'bin'))}":$PATH"`,
    `export EXACT_SPIRV_VAL=${quote(join(dir, 'bin/spirv-val'))}`,
    // The driver would otherwise keep compiled shaders under the home directory.
    'export MESA_SHADER_CACHE_DISABLE=true',
  ].join('\n');
}

async function listed(dir, prefix = '') {
  const entries = await readdir(join(dir, prefix), { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const path = join(prefix, entry.name);
    files.push(...(entry.isDirectory() ? await listed(dir, path) : [path]));
  }
  return files;
}

/** Holds an installation to the pins without changing it: exactly the pinned files, each with its SHA-256. */
export async function checkInstallation(dir, packages, fix) {
  const pins = new Map(packages.flatMap(row => Object.entries(row.files)).map(([kept, [, hash]]) => [kept, hash]));
  const found = await listed(dir).catch(() => refuse(`no Vulkan environment is installed at ${dir}; fix: ${fix}`));
  for (const kept of found) if (!pins.has(kept)) refuse(`${join(dir, kept)} is not a pinned file; fix: ${fix}`);
  for (const [kept, hash] of pins) {
    const bytes = await readFile(join(dir, kept)).catch(() => refuse(`${join(dir, kept)} is missing; fix: ${fix}`));
    const held = sha256(bytes);
    if (held !== hash) refuse(`${join(dir, kept)} is not the pinned file (SHA-256 ${held}, pinned ${hash}); fix: ${fix}`);
  }
}

/** Runs the installed tools as the rows do: every library resolves, spirv-val is the bake's version and the loader finds the software device and the layer. */
export function checkTools(dir, packages, line = validatorLine()) {
  const env = {
    ...process.env,
    VK_DRIVER_FILES: join(dir, 'icd.d/lvp_icd.json'),
    VK_LAYER_PATH: join(dir, 'explicit_layer.d'),
    LD_LIBRARY_PATH: join(dir, 'lib'),
    MESA_SHADER_CACHE_DISABLE: 'true',
  };
  const run = (program, args) => spawnSync(program, args, { env, encoding: 'utf8' });
  for (const kept of packages.flatMap(row => Object.keys(row.files)).filter(kept => !kept.endsWith('.json'))) {
    const missing = run('ldd', [join(dir, kept)]).stdout.match(/^\s*(\S+) => not found$/m)?.[1];
    if (missing) refuse(`${kept} needs ${missing}, which neither the installation nor this host provides; fix: install the host package that provides ${missing}`);
  }
  const validator = run(join(dir, 'bin/spirv-val'), ['--version']);
  if (validator.status !== 0 || !validator.stdout.startsWith(line)) refuse(`bin/spirv-val does not print "${line.trim()}", the version gpu/bake/src/vulkan.rs requires; fix: pin that version's package`);
  const summary = run(join(dir, 'bin/vulkaninfo'), ['--summary']);
  const shown = /deviceType *= PHYSICAL_DEVICE_TYPE_CPU/.test(summary.stdout) && summary.stdout.includes('VK_LAYER_KHRONOS_validation');
  if (summary.status !== 0 || !shown) refuse(`vulkaninfo --summary shows no software device or no validation layer: ${(summary.stderr || summary.stdout).trim().split('\n')[0]}`);
}

async function lock(path) {
  for (let attempt = 0; attempt < 6000; attempt++) {
    try {
      await mkdir(path);
      return;
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
      await Bun.sleep(100);
    }
  }
  refuse(`${path} stayed locked for 10 minutes; fix: confirm no installer is running, remove the lock, and repeat`);
}

/** Installs the pins under `root`, leaving an installation that holds alone; returns its directory and the packages fetched. */
export async function install(root, packages, { fetched = fetch, tools = checkTools, log = () => {} } = {}) {
  const dir = installation(root, packages);
  const fix = fixFor(root);
  const holds = () => checkInstallation(dir, packages, fix).then(() => true, () => false);
  // An installation that holds is left alone, unread by anything but the check: a build may be running from it.
  if (await holds()) {
    tools(dir, packages);
    return { dir, fetched: [] };
  }
  await mkdir(root, { recursive: true });
  await lock(join(root, '.installing'));
  if (await holds()) {
    await rm(join(root, '.installing'), { recursive: true, force: true });
    tools(dir, packages);
    return { dir, fetched: [] };
  }
  const scratch = await mkdtemp(join(tmpdir(), 'exact3-vulkan-'));
  const staging = await mkdtemp(join(root, '.staging-'));
  const got = [];
  try {
    for (const row of packages) {
      const url = `${ARCHIVE}/${row.pool}/${packageFile(row)}`;
      const started = performance.now();
      const response = await fetched(url, { signal: AbortSignal.timeout(600_000) });
      if (!response.ok) refuse(`${url} answered ${response.status}; fix: pin the version the archive's index now publishes`);
      const bytes = Buffer.from(await response.arrayBuffer());
      if (bytes.length !== row.bytes || sha256(bytes) !== row.sha256) refuse(`${url} is not the pinned package (${bytes.length} bytes, SHA-256 ${sha256(bytes)}); fix: do not unpack it, and read the archive's signed index`);
      log(`fetched ${packageFile(row)}: ${bytes.length} bytes in ${((performance.now() - started) / 1000).toFixed(1)} s`);
      got.push(row.name);
      const own = await mkdtemp(join(scratch, `${row.name}-`));
      await writeFile(join(own, 'package.deb'), bytes);
      const members = Object.values(row.files).map(([member]) => member);
      const unpack = spawnSync('sh', ['-c', 'deb=$1 into=$2; shift 2; dpkg-deb --fsys-tarfile "$deb" | tar -x -C "$into" "$@"', 'sh', join(own, 'package.deb'), own, ...members], { encoding: 'utf8' });
      if (unpack.status !== 0) refuse(`cannot unpack ${packageFile(row)}: ${unpack.stderr.trim()}; fix: run it where dpkg-deb and tar are installed`);
      for (const [kept, [member, hash]] of Object.entries(row.files)) {
        const held = sha256(await readFile(join(own, member)));
        if (held !== hash) refuse(`${member} of ${packageFile(row)} is not the pinned file (SHA-256 ${held}); fix: read the unpacked package and pin its files`);
        await mkdir(join(staging, dirname(kept)), { recursive: true });
        await copyFile(join(own, member), join(staging, kept));
        await chmod(join(staging, kept), kept.endsWith('.json') ? 0o644 : 0o755);
      }
      await rm(own, { recursive: true, force: true });
    }
    await checkInstallation(staging, packages, fix);
    tools(staging, packages);
    await rename(dir, `${staging}.replaced`).catch(error => {
      if (error.code !== 'ENOENT') throw error;
    });
    await rename(staging, dir);
  } finally {
    await rm(scratch, { recursive: true, force: true });
    await rm(staging, { recursive: true, force: true });
    await rm(`${staging}.replaced`, { recursive: true, force: true });
    await rm(join(root, '.installing'), { recursive: true, force: true });
  }
  await checkInstallation(dir, packages, fix);
  tools(dir, packages);
  return { dir, fetched: got };
}

if (import.meta.main) {
  try {
    let root = defaultRoot();
    let check = false;
    const args = process.argv.slice(2);
    for (let at = 0; at < args.length; at++) {
      if (args[at] === '--check') check = true;
      else if (args[at] === '--dir' && args[at + 1]) root = resolve(args[++at]);
      else refuse(USAGE);
    }
    const packages = pinned(hostPlatform());
    const dir = installation(root, packages);
    if (check) {
      await checkInstallation(dir, packages, fixFor(root));
      checkTools(dir, packages);
      console.error(`${dir} holds the pins`);
    } else {
      const { fetched } = await install(root, packages, { log: line => console.error(line) });
      console.error(fetched.length ? `installed ${dir}` : `${dir} holds the pins; nothing fetched or written`);
    }
    console.log(environment(dir));
  } catch (error) {
    if (!(error instanceof Refusal)) throw error;
    console.error(`vulkan-environment: ${error.message}`);
    process.exit(1);
  }
}
