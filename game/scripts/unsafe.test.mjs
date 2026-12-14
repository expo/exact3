// The `no-unsafe` step's seeds: each is written into a copy of a tiny workspace and must be
// refused, by name, by the step or by the compiler run after it, as `scripts/check` runs them.
import { afterAll, expect, test } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { checkUnsafe } from './unsafe.mjs';

const manifest = (name, extra = '') => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n${extra}`;
const workspace = {
  'Cargo.toml': '[workspace]\nmembers = ["plain", "denied", "tool", "maker", "crates/*"]\nresolver = "2"\n',
  'plain/Cargo.toml': manifest('fixture-plain'),
  'plain/src/lib.rs': '//! Forbids unsafe code.\n\n#![forbid(unsafe_code)]\n\nmacro_rules! twice {\n    ($e:expr) => {\n        $e + $e\n    };\n}\npub fn four() -> u32 {\n    twice!(2)\n}\n',
  'denied/Cargo.toml': manifest('fixture-denied', '[[example]]\nname = "module"\ncrate-type = ["cdylib"]\n'),
  'denied/examples/module.rs': '//! A module a page loads.\n#![deny(unsafe_code)]\npub fn two() -> u32 {\n    2\n}\n',
  'denied/src/lib.rs': '#![deny(unsafe_code)]\n\n/// # Safety\n/// Nothing to keep.\n#[doc(hidden)]\n#[cfg(debug_assertions)]\n// A development-only door.\n#[allow(unsafe_code)]\npub unsafe fn door() {}\n',
  'tool/Cargo.toml': manifest('fixture-tool'),
  'tool/src/main.rs': '#![forbid(unsafe_code)]\nfn main() {}\n',
  'tool/src/bin/second.rs': '#![forbid(unsafe_code)]\nfn main() {}\n',
  'maker/Cargo.toml': manifest('fixture-maker', '[lib]\nproc-macro = true\n'),
  'maker/src/lib.rs': '#![forbid(unsafe_code)]\nextern crate proc_macro;\nuse proc_macro::TokenStream;\n#[proc_macro]\npub fn nothing(_: TokenStream) -> TokenStream {\n    TokenStream::new()\n}\n',
  'crates/first/Cargo.toml': manifest('fixture-first'),
  'crates/first/src/lib.rs': '#![forbid(unsafe_code)]\npub fn one() -> u32 {\n    1\n}\n',
};
const fixtureRules = {
  exempt: [],
  deny: { 'fixture-denied': ['denied/src/lib.rs: #[doc(hidden)] #[cfg(debug_assertions)] #[allow(unsafe_code)] pub unsafe fn door()'] },
  macros: [],
  modules: { 'fixture-denied': ['module'] },
};
const read = 'pub fn read(x: &u8) -> u8 {\n    unsafe { core::ptr::read(x) }\n}\n';
const plain = workspace['plain/src/lib.rs'];
const denied = workspace['denied/src/lib.rs'];

// Each seed: the files it writes (null deletes), who refuses it, and what the refusal names.
const seeds = {
  'unsafe in a build script': {
    files: { 'plain/build.rs': '#![forbid(unsafe_code)]\nfn main() {\n    let x = 1u8;\n    let _ = unsafe { core::ptr::read(&x) };\n}\n' },
    compiler: ['plain/build.rs', 'usage of an `unsafe` block'],
  },
  'a build script without the attribute': {
    files: { 'plain/build.rs': 'fn main() {\n    let x = 1u8;\n    let _ = unsafe { core::ptr::read(&x) };\n}\n' },
    step: ['plain/build.rs: the custom-build target'],
  },
  'unsafe in a helper outside src brought in by #[path]': {
    files: { 'plain/src/lib.rs': `${plain}#[path = "../../shared/helper.rs"]\nmod helper;\n`, 'shared/helper.rs': read },
    compiler: ['shared/helper.rs', 'usage of an `unsafe` block'],
  },
  "unsafe in a macro's expansion": {
    files: { 'plain/src/lib.rs': `${plain}macro_rules! peek {\n    ($x:expr) => {\n        unsafe { core::ptr::read($x) }\n    };\n}\npub fn peeked(x: &u8) -> u8 {\n    peek!(x)\n}\n` },
    compiler: ['plain/src/lib.rs', 'usage of an `unsafe` block'],
  },
  "unsafe in an exported macro's definition": {
    files: { 'plain/src/lib.rs': `${plain}#[macro_export]\nmacro_rules! peek_out {\n    ($x:expr) => {\n        unsafe { core::ptr::read($x) }\n    };\n}\n` },
    step: ['plain/src/lib.rs:14: macro `peek_out` expands to `unsafe`'],
  },
  "unsafe in a conditionally exported macro's definition": {
    files: { 'plain/src/lib.rs': `${plain}#[cfg_attr(all(), macro_export)]\nmacro_rules! peek_out {\n    ($x:expr) => {\n        unsafe { core::ptr::read($x) }\n    };\n}\n` },
    step: ['plain/src/lib.rs:14: macro `peek_out` expands to `unsafe`'],
  },
  "unsafe in a conditionally exported raw identifier macro's definition": {
    files: { 'plain/src/lib.rs': `${plain}#[cfg_attr(all(), macro_export)]\nmacro_rules! r#peek {\n    ($x:expr) => {\n        unsafe { core::ptr::read($x) }\n    };\n}\n` },
    step: ['plain/src/lib.rs:14: macro `r#peek` expands to `unsafe`'],
  },
  "unsafe in a spaced exported macro's definition": {
    files: { 'plain/src/lib.rs': `${plain}# [macro_export]\nmacro_rules! peek_out {\n    ($x:expr) => {\n        unsafe { core::ptr::read($x) }\n    };\n}\n` },
    step: ['plain/src/lib.rs:14: macro `peek_out` expands to `unsafe`'],
  },
  'unsafe in a crate that is a glob member': {
    files: { 'crates/late/Cargo.toml': manifest('fixture-late'), 'crates/late/src/lib.rs': read },
    step: ['crates/late/src/lib.rs: the lib target `fixture_late`'],
  },
  'a crate root missing the attribute': {
    files: { 'plain/src/lib.rs': plain.replace('#![forbid(unsafe_code)]\n', '') },
    step: ['plain/src/lib.rs: the lib target `fixture_plain`'],
  },
  'a second binary missing the attribute': {
    files: { 'tool/src/bin/second.rs': 'fn main() {}\n' },
    step: ['tool/src/bin/second.rs: the bin target `second`'],
  },
  'an extra #[allow(unsafe_code)] in a deny crate': {
    files: { 'denied/src/lib.rs': `${denied}#[allow(unsafe_code)]\npub fn extra() {}\n` },
    step: ['denied/src/lib.rs:10: #[allow(unsafe_code)] is not a listed allowance of fixture-denied: denied/src/lib.rs: #[allow(unsafe_code)] pub fn extra()'],
  },
  'a listed allowance removed': {
    files: { 'denied/src/lib.rs': '#![deny(unsafe_code)]\n' },
    step: ['denied/src/lib.rs: the listed allowance is gone'],
  },
  "the cfg removed from a listed allowance": {
    files: { 'denied/src/lib.rs': denied.replace('#[cfg(debug_assertions)]\n', '') },
    step: ['is not a listed allowance of fixture-denied: denied/src/lib.rs: #[doc(hidden)] #[allow(unsafe_code)] pub unsafe fn door()', 'the listed allowance is gone'],
  },
  "a module's entry point without its attribute": {
    files: { 'denied/examples/module.rs': 'pub fn two() -> u32 {\n    2\n}\n' },
    step: ['denied/examples/module.rs: the example target `module` of fixture-denied does not open with #![deny(unsafe_code)]'],
  },
  "an extra #[allow(unsafe_code)] in a module's entry point": {
    files: { 'denied/examples/module.rs': '#![deny(unsafe_code)]\n#[allow(unsafe_code)]\npub fn two() -> u32 {\n    2\n}\n' },
    step: ['denied/examples/module.rs:2: #[allow(unsafe_code)] is not a listed allowance of fixture-denied'],
  },
  'a second module that is not listed': {
    files: { 'denied/Cargo.toml': manifest('fixture-denied', '[[example]]\nname = "module"\ncrate-type = ["cdylib"]\n[[example]]\nname = "other"\ncrate-type = ["cdylib"]\n'), 'denied/examples/other.rs': 'pub fn three() -> u32 {\n    3\n}\n' },
    step: ['denied/examples/other.rs: the cdylib example `other` of fixture-denied is not among its listed modules'],
  },
  'a listed module that is no cdylib example': {
    files: { 'denied/Cargo.toml': manifest('fixture-denied') },
    step: ['fixture-denied: the listed module `module` is no cdylib example of it'],
  },
  'a procedural macro that emits unsafe code': {
    files: { 'maker/src/lib.rs': workspace['maker/src/lib.rs'].replace('TokenStream::new()', '"unsafe fn hidden() {}".parse().unwrap()') },
    step: ['maker/src/lib.rs:6: procedural macro fixture-maker holds `unsafe`'],
  },
};

const scratch = mkdtempSync(join(tmpdir(), 'exact-game-unsafe-'));
const toolchain = join(import.meta.dir, '..', '..', 'rust-toolchain.toml');
afterAll(() => rmSync(scratch, { recursive: true, force: true }));

function write(name, files) {
  const root = join(scratch, name.replace(/\W+/g, '-'));
  for (const [path, text] of Object.entries({ ...workspace, ...files })) {
    if (text === null) continue;
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  }
  copyFileSync(toolchain, join(root, 'rust-toolchain.toml'));
  return root;
}

test('Cargo diagnostics name the same fixture on Windows and Unix', () => {
  for (const [root, diagnostic] of [
    ['/tmp/fixture', '/tmp/fixture/plain/build.rs:4:13'],
    [String.raw`C:\temp\fixture`, String.raw`C:\temp\fixture\plain\build.rs:4:13`],
  ]) {
    expect(fixtureDiagnostics(root, diagnostic)).toBe('plain/build.rs:4:13');
  }
});

function fixtureDiagnostics(root, stderr) {
  const prefix = root.replaceAll('\\', '/') + '/';
  return stderr.replaceAll('\\', '/').split(prefix).join('');
}

function compile(root) {
  const run = spawnSync('cargo', ['check', '--workspace', '--all-targets', '--offline', '--keep-going', '--message-format', 'short'], {
    cwd: root, encoding: 'utf8', env: { ...process.env, CARGO_TARGET_DIR: join(scratch, 'target') },
  });
  return { ok: run.status === 0, output: fixtureDiagnostics(root, run.stderr) };
}

test('the fixture as written passes the step and the compiler', () => {
  const root = write('clean', {});
  expect(checkUnsafe(root, fixtureRules)).toEqual([]);
  const built = compile(root);
  expect(built.output).not.toContain('error');
  expect(built.ok).toBe(true);
}, 120_000);

test('an allowance belongs to the crate that compiles the item', () => {
  const root = write('different-owner', { 'plain/src/lib.rs': '#![deny(unsafe_code)]\n' });
  const item = fixtureRules.deny['fixture-denied'][0];
  const deny = { ...fixtureRules.deny, 'fixture-plain': [item] };
  expect(checkUnsafe(root, { ...fixtureRules, deny })).toEqual([
    `denied/src/lib.rs: the listed allowance is gone from fixture-plain: ${item}; restore it or remove it from the list`,
  ]);
});

for (const [name, seed] of Object.entries(seeds)) {
  test(`seeded: ${name} is refused`, () => {
    const root = write(name, seed.files);
    const errors = checkUnsafe(root, fixtureRules).join('\n');
    if (seed.step) {
      for (const text of seed.step) expect(errors).toContain(text);
      return;
    }
    expect(errors).toBe('');
    const built = compile(root);
    expect(built.ok).toBe(false);
    for (const text of seed.compiler) expect(built.output).toContain(text);
  }, 120_000);
}
