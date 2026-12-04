#!/usr/bin/env bun
/**
 * SDK-tools-only Android APK builder and verifier (LLP 1183.014 N13).
 *
 * Uses Cargo + NDK clang + aapt2 + javac + d8 + zipalign + apksigner + keytool.
 * No Gradle. Verifies 16 KB ELF LOAD alignment, uncompressed page-aligned .so,
 * minSdk 33 / targetSdk 35 launcher badging, and v2+ APK signature on every build.
 *
 * Usage:
 *   bun android/shell/scripts/build-apk.mjs [--variant debug|release] [--assets <dir>] [--out <path>]
 */

import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { deflateRawSync } from 'node:zlib';

const REPO_ROOT = resolve(dirname(import.meta.path), '../../..');
const SHELL_DIR = join(REPO_ROOT, 'android/shell');
const GAME_DIR = join(REPO_ROOT, 'game');

function parseArgs(argv) {
  const opts = {
    variant: 'debug',
    appId: null,
    label: 'Exact Game',
    assetsDir: null,
    out: null,
    skipCargo: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--variant') opts.variant = argv[++i];
    else if (a === '--app-id') opts.appId = argv[++i];
    else if (a === '--label') opts.label = argv[++i];
    else if (a === '--assets') opts.assetsDir = resolve(argv[++i]);
    else if (a === '--out') opts.out = resolve(argv[++i]);
    else if (a === '--skip-cargo') opts.skipCargo = true;
    else throw new Error(`unknown argument: ${a}`);
  }
  if (opts.variant !== 'debug' && opts.variant !== 'release') {
    throw new Error(`--variant must be debug or release, got: ${opts.variant}`);
  }
  if (!opts.appId) {
    opts.appId = opts.variant === 'debug' ? 'org.exact.game.debug' : 'org.exact.game';
  }
  if (!opts.out) {
    opts.out = join(GAME_DIR, 'target/android-apk', `exact-game-${opts.variant}.apk`);
  }
  return opts;
}

function newestDir(parent) {
  if (!existsSync(parent)) return null;
  const entries = readdirSync(parent)
    .filter((name) => !name.startsWith('.'))
    .sort((a, b) => b.localeCompare(a, undefined, { numeric: true }));
  return entries.length ? join(parent, entries[0]) : null;
}

function findTools() {
  const sdk = process.env.ANDROID_SDK_ROOT || process.env.ANDROID_HOME || join(homedir(), 'Library/Android/sdk');
  if (!existsSync(sdk)) {
    throw new Error(`Android SDK not found at ${sdk}; fix: set ANDROID_SDK_ROOT`);
  }
  const buildTools = newestDir(join(sdk, 'build-tools'));
  if (!buildTools) throw new Error(`no Android build-tools under ${sdk}/build-tools`);
  const platformDir = newestDir(join(sdk, 'platforms'));
  if (!platformDir) throw new Error(`no Android platforms under ${sdk}/platforms`);
  const androidJar = join(platformDir, 'android.jar');
  if (!existsSync(androidJar)) throw new Error(`missing ${androidJar}`);

  const ndkRoot = newestDir(join(sdk, 'ndk'));
  if (!ndkRoot) throw new Error(`no Android NDK under ${sdk}/ndk`);
  const prebuiltRoot = join(ndkRoot, 'toolchains/llvm/prebuilt');
  const prebuiltDir = newestDir(prebuiltRoot);
  if (!prebuiltDir) throw new Error(`no LLVM prebuilt toolchain under ${prebuiltRoot}`);
  const ndkBin = join(prebuiltDir, 'bin');

  const tools = {
    sdk,
    buildTools,
    androidJar,
    ndkBin,
    clang: join(ndkBin, 'aarch64-linux-android33-clang'),
    ar: join(ndkBin, 'llvm-ar'),
    aapt2: join(buildTools, 'aapt2'),
    d8: join(buildTools, 'd8'),
    zipalign: join(buildTools, 'zipalign'),
    apksigner: join(buildTools, 'apksigner'),
    javac: 'javac',
    keytool: 'keytool',
  };
  for (const key of ['clang', 'ar', 'aapt2', 'd8', 'zipalign', 'apksigner']) {
    if (!existsSync(tools[key])) {
      throw new Error(`missing required Android SDK/NDK tool ${key} at ${tools[key]}`);
    }
  }
  return tools;
}

/** Verify ELF64 PT_LOAD segments are aligned to at least 16 KB (LLP 1183.014 N13). */
function verifyElf16kAlignment(soPath) {
  const buf = readFileSync(soPath);
  if (buf.length < 64 || buf[0] !== 0x7f || buf[1] !== 0x45 || buf[2] !== 0x4c || buf[3] !== 0x46) {
    throw new Error(`${soPath}: not an ELF file`);
  }
  if (buf[4] !== 2 || buf[5] !== 1) {
    throw new Error(`${soPath}: expected 64-bit little-endian ELF`);
  }
  const ePhoff = Number(buf.readBigUInt64LE(32));
  const ePhentsize = buf.readUInt16LE(54);
  const ePhnum = buf.readUInt16LE(56);
  let loadSegments = 0;
  for (let i = 0; i < ePhnum; i++) {
    const off = ePhoff + i * ePhentsize;
    const pType = buf.readUInt32LE(off);
    if (pType === 1) {
      // PT_LOAD
      loadSegments++;
      const pAlign = Number(buf.readBigUInt64LE(off + 48));
      if (pAlign < 16384 || pAlign % 16384 !== 0) {
        throw new Error(
          `${soPath}: PT_LOAD segment ${i} has p_align=${pAlign} (< 16384); fix: link with -Wl,-z,max-page-size=16384`,
        );
      }
    }
  }
  if (loadSegments === 0) {
    throw new Error(`${soPath}: no PT_LOAD segments found`);
  }
  return loadSegments;
}

// --- Minimal ZIP reader/writer preserving exact stored vs deflated entries ---
const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

/** Read raw ZIP entries (preserving already-compressed bytes & method). */
function readZipEntries(zipBuf) {
  let eocd = -1;
  for (let i = zipBuf.length - 22; i >= Math.max(0, zipBuf.length - 65557); i--) {
    if (zipBuf.readUInt32LE(i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new Error('corrupt zip: missing EOCD');
  const cdCount = zipBuf.readUInt16LE(eocd + 10);
  let cdOff = zipBuf.readUInt32LE(eocd + 16);
  const entries = [];
  for (let i = 0; i < cdCount; i++) {
    if (zipBuf.readUInt32LE(cdOff) !== 0x02014b50) throw new Error('corrupt zip central dir');
    const method = zipBuf.readUInt16LE(cdOff + 10);
    const crc = zipBuf.readUInt32LE(cdOff + 16);
    const compSize = zipBuf.readUInt32LE(cdOff + 20);
    const uncompSize = zipBuf.readUInt32LE(cdOff + 24);
    const nameLen = zipBuf.readUInt16LE(cdOff + 28);
    const extraLen = zipBuf.readUInt16LE(cdOff + 30);
    const commentLen = zipBuf.readUInt16LE(cdOff + 32);
    const localOff = zipBuf.readUInt32LE(cdOff + 42);
    const name = zipBuf.subarray(cdOff + 46, cdOff + 46 + nameLen).toString('utf8');
    cdOff += 46 + nameLen + extraLen + commentLen;

    const lNameLen = zipBuf.readUInt16LE(localOff + 26);
    const lExtraLen = zipBuf.readUInt16LE(localOff + 28);
    const dataStart = localOff + 30 + lNameLen + lExtraLen;
    const rawData = zipBuf.subarray(dataStart, dataStart + compSize);
    entries.push({ name, method, crc, compSize, uncompSize, rawData });
  }
  return entries;
}

function makeEntry(name, data, storeUncompressed) {
  const crc = crc32(data);
  if (storeUncompressed) {
    return { name, method: 0, crc, compSize: data.length, uncompSize: data.length, rawData: data };
  }
  const comp = deflateRawSync(data, { level: 6 });
  return { name, method: 8, crc, compSize: comp.length, uncompSize: data.length, rawData: comp };
}

function writeZip(entries) {
  const localParts = [];
  const cdParts = [];
  let offset = 0;
  for (const e of entries) {
    const nameBuf = Buffer.from(e.name, 'utf8');
    const lh = Buffer.alloc(30);
    lh.writeUInt32LE(0x04034b50, 0);
    lh.writeUInt16LE(20, 4);
    lh.writeUInt16LE(0, 6);
    lh.writeUInt16LE(e.method, 8);
    lh.writeUInt16LE(0, 10);
    lh.writeUInt16LE(0, 12);
    lh.writeUInt32LE(e.crc, 14);
    lh.writeUInt32LE(e.compSize, 18);
    lh.writeUInt32LE(e.uncompSize, 22);
    lh.writeUInt16LE(nameBuf.length, 26);
    lh.writeUInt16LE(0, 28);
    localParts.push(lh, nameBuf, e.rawData);

    const cd = Buffer.alloc(46);
    cd.writeUInt32LE(0x02014b50, 0);
    cd.writeUInt16LE(20, 4);
    cd.writeUInt16LE(20, 6);
    cd.writeUInt16LE(0, 8);
    cd.writeUInt16LE(e.method, 10);
    cd.writeUInt16LE(0, 12);
    cd.writeUInt16LE(0, 14);
    cd.writeUInt32LE(e.crc, 16);
    cd.writeUInt32LE(e.compSize, 20);
    cd.writeUInt32LE(e.uncompSize, 24);
    cd.writeUInt16LE(nameBuf.length, 28);
    cd.writeUInt16LE(0, 30);
    cd.writeUInt16LE(0, 32);
    cd.writeUInt16LE(0, 34);
    cd.writeUInt16LE(0, 36);
    cd.writeUInt32LE(0, 38);
    cd.writeUInt32LE(offset, 42);
    cdParts.push(cd, nameBuf);

    offset += 30 + nameBuf.length + e.compSize;
  }
  const cdBuf = Buffer.concat(cdParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(cdBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);
  return Buffer.concat([...localParts, cdBuf, eocd]);
}

function collectFiles(root, base = root, out = []) {
  for (const entry of readdirSync(root, { withFileTypes: true })) {
    const full = join(root, entry.name);
    if (entry.isDirectory()) collectFiles(full, base, out);
    else out.push({ rel: relative(base, full).replace(/\\/g, '/'), full });
  }
  return out;
}

function ensureDevKeystore(keytool) {
  const keystore = join(homedir(), '.exact-android-dev.keystore');
  if (!existsSync(keystore)) {
    execFileSync(
      keytool,
      [
        '-genkeypair',
        '-v',
        '-keystore',
        keystore,
        '-storepass',
        'exactdev',
        '-keypass',
        'exactdev',
        '-alias',
        'exactdev',
        '-keyalg',
        'RSA',
        '-keysize',
        '2048',
        '-validity',
        '10000',
        '-dname',
        'CN=Exact Dev,O=Exact,C=US',
      ],
      { stdio: 'pipe' },
    );
  }
  return keystore;
}

function main() {
  const started = Date.now();
  const opts = parseArgs(process.argv.slice(2));
  const tools = findTools();

  const profileDir = opts.variant === 'release' ? 'release' : 'debug';
  const soPath = join(GAME_DIR, 'target/aarch64-linux-android', profileDir, 'libexact_game_android.so');

  // 1. Build native cdylib for aarch64-linux-android with 16 KB page alignment.
  if (!opts.skipCargo) {
    const cargoArgs = ['build', '-p', 'exact-game-android', '--target', 'aarch64-linux-android'];
    if (opts.variant === 'release') cargoArgs.push('--release');
    execFileSync('cargo', cargoArgs, {
      cwd: GAME_DIR,
      stdio: 'inherit',
      env: {
        ...process.env,
        CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS || '4',
        CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER: tools.clang,
        CC_aarch64_linux_android: tools.clang,
        AR_aarch64_linux_android: tools.ar,
        RUSTFLAGS: [process.env.RUSTFLAGS || '', '-C link-arg=-Wl,-z,max-page-size=16384'].filter(Boolean).join(' '),
      },
    });
  }
  if (!existsSync(soPath)) {
    throw new Error(`missing built native library at ${soPath}`);
  }
  const loadSegments = verifyElf16kAlignment(soPath);

  const work = mkdtempSync(join(tmpdir(), 'exact-apk-'));
  try {
    // 2. Render variant manifest and run aapt2 link.
    const manifestTemplate = readFileSync(join(SHELL_DIR, 'manifest/AndroidManifest.xml'), 'utf8');
    const manifestText = manifestTemplate
      .replace(/__APPLICATION_ID__/g, opts.appId)
      .replace(/__APP_LABEL__/g, opts.label)
      .replace(/__DEBUGGABLE__/g, opts.variant === 'debug' ? 'true' : 'false');
    const manifestPath = join(work, 'AndroidManifest.xml');
    writeFileSync(manifestPath, manifestText, 'utf8');

    const baseApk = join(work, 'base.apk');
    execFileSync(
      tools.aapt2,
      [
        'link',
        '--min-sdk-version',
        '33',
        '--target-sdk-version',
        '35',
        '-I',
        tools.androidJar,
        '--manifest',
        manifestPath,
        '-o',
        baseApk,
      ],
      { stdio: 'pipe' },
    );

    // 3. Compile GameActivity.java -> classes.dex via javac + d8 --min-api 33.
    const classesDir = join(work, 'classes');
    const dexDir = join(work, 'dex');
    mkdirSync(classesDir, { recursive: true });
    mkdirSync(dexDir, { recursive: true });
    const javaSrc = join(SHELL_DIR, 'java/org/exact/game/GameActivity.java');
    execFileSync(tools.javac, ['--release', '17', '-cp', tools.androidJar, '-d', classesDir, javaSrc], {
      stdio: 'pipe',
    });
    const classFiles = collectFiles(classesDir)
      .filter((f) => f.rel.endsWith('.class'))
      .map((f) => f.full);
    execFileSync(tools.d8, ['--min-api', '33', '--lib', tools.androidJar, '--output', dexDir, ...classFiles], {
      stdio: 'pipe',
    });
    const dexPath = join(dexDir, 'classes.dex');

    // 4. Assemble unaligned APK with uncompressed .so and uncompressed resources.arsc.
    const entries = readZipEntries(readFileSync(baseApk));
    const dexBytes = readFileSync(dexPath);
    const soBytes = readFileSync(soPath);
    entries.push(makeEntry('classes.dex', dexBytes, false));
    entries.push(makeEntry('lib/arm64-v8a/libexact_game_android.so', soBytes, true));

    if (opts.assetsDir && existsSync(opts.assetsDir)) {
      for (const file of collectFiles(opts.assetsDir)) {
        entries.push(makeEntry(`assets/${file.rel}`, readFileSync(file.full), true));
      }
    }

    const unalignedApk = join(work, 'unaligned.apk');
    const alignedApk = join(work, 'aligned.apk');
    writeFileSync(unalignedApk, writeZip(entries));

    // 5. Align (16 KB page alignment for uncompressed .so, 4-byte for other stored entries).
    execFileSync(tools.zipalign, ['-P', '16', '-f', '4', unalignedApk, alignedApk], { stdio: 'pipe' });

    // 6. Sign with scheme v2+ using development keystore outside the tree.
    const keystore = ensureDevKeystore(tools.keytool);
    mkdirSync(dirname(opts.out), { recursive: true });
    execFileSync(
      tools.apksigner,
      [
        'sign',
        '--v2-signing-enabled',
        'true',
        '--v3-signing-enabled',
        'true',
        '--ks',
        keystore,
        '--ks-pass',
        'pass:exactdev',
        '--key-pass',
        'pass:exactdev',
        '--ks-key-alias',
        'exactdev',
        '--out',
        opts.out,
        alignedApk,
      ],
      { stdio: 'pipe' },
    );

    // 7. Automated N13 post-build verifications.
    const alignOut = execFileSync(tools.zipalign, ['-c', '-P', '16', '-v', '4', opts.out], {
      encoding: 'utf8',
    });
    if (!alignOut.includes('lib/arm64-v8a/libexact_game_android.so (OK')) {
      throw new Error(`zipalign verification did not confirm 16 KB alignment of libexact_game_android.so:\n${alignOut}`);
    }

    const badging = execFileSync(tools.aapt2, ['dump', 'badging', opts.out], { encoding: 'utf8' });
    if (!badging.includes("minSdkVersion:'33'") && !badging.includes("sdkVersion:'33'")) {
      throw new Error(`aapt2 badging missing minSdk 33:\n${badging}`);
    }
    if (!badging.includes("targetSdkVersion:'35'")) {
      throw new Error(`aapt2 badging missing targetSdk 35:\n${badging}`);
    }
    if (opts.variant === 'debug' && !badging.includes('application-debuggable')) {
      throw new Error(`debug APK missing application-debuggable:\n${badging}`);
    }
    if (opts.variant === 'release' && badging.includes('application-debuggable')) {
      throw new Error(`release APK unexpectedly marked application-debuggable:\n${badging}`);
    }
    if (!badging.includes("launchable-activity: name='org.exact.game.GameActivity'")) {
      throw new Error(`aapt2 badging missing launchable GameActivity:\n${badging}`);
    }

    const verifyOut = execFileSync(tools.apksigner, ['verify', '--verbose', opts.out], { encoding: 'utf8' });
    const v2OrLater =
      verifyOut.includes('Verified using v2 scheme (APK Signature Scheme v2): true') ||
      verifyOut.includes('Verified using v3 scheme (APK Signature Scheme v3): true');
    if (!v2OrLater) {
      throw new Error(`apksigner v2/v3 verification failed:\n${verifyOut}`);
    }

    const summary = {
      ok: true,
      apk: opts.out,
      variant: opts.variant,
      application_id: opts.appId,
      elf_pt_load_segments_16k_aligned: loadSegments,
      apk_bytes: statSync(opts.out).size,
      so_bytes: soBytes.length,
      dex_bytes: dexBytes.length,
      elapsed_ms: Date.now() - started,
    };
    console.log(JSON.stringify(summary, null, 2));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

main();
