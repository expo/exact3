import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test } from 'bun:test';

test('architecture comparisons run executable x86 on an arm host and both wasm legs', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'game-architecture-legs-'));
  const driver = resolve('game/scripts/architectures');
  const script = async (name, text) => writeFile(join(dir, name), '#!/bin/sh\n' + text, { mode: 0o755 });
  try {
    await script('cargo', `case "$*" in
      *--target*x86_64*) echo x86_64 >> "$TRACE"
        [ "$FAULT" != x86-missing ] || exit 1
        if [ "$FAULT" = x86-changed ]; then echo '0 0x9999 0x5678'; else echo '0 0x1234 0x5678'; fi;;
      *"run "*" -- run "*) echo '0 0x1234 0x5678';;
    esac\n`);
    await script('uname', 'echo arm64\n');
    await script('arch', '[ "$*" = "-x86_64 /usr/bin/true" ]\n');
    await script('bun', `case "$1" in
      */artifact.mjs) printf '%s\n' "$MODULE"; exit 0;;
      */optimizer.mjs) echo optimized >> "$TRACE"; exit 0;;
    esac
    case "$*" in *optimized.wasm*) leg=optimized;; *) leg=compiler;; esac
    echo "$leg" >> "$TRACE"
    if [ "$FAULT" = "$leg" ]; then echo "0 0x9999 0x5678"; else echo "0 0x1234 0x5678"; fi
    `);
    const accept = async (fault, path = driver) => {
      const trace = join(dir, 'trace');
      const module = join(dir, 'module.wasm');
      await writeFile(trace, '');
      await writeFile(module, 'module');
      const child = Bun.spawn(['sh', path, 'fixture', 'drive'], {
        stdout: 'pipe', stderr: 'pipe', env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, TRACE: trace, FAULT: fault, MODULE: module },
      });
      const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
      return { code, text: out + err, legs: (await readFile(trace, 'utf8')).trim().split('\n') };
    };
    const check = good => {
      assert.equal(good.code, 0, good.text);
      for (const leg of ['x86_64', 'compiler', 'optimized']) assert(good.legs.includes(leg), `missing ${leg} comparison`);
    };
    check(await accept(''));
    const source = await readFile(driver, 'utf8');
    const skipped = source.replace('if arch -x86_64 /usr/bin/true 2>/dev/null; then', 'if false; then');
    assert.notEqual(skipped, source);
    const mutant = join(dir, 'skipped-x86');
    await writeFile(mutant, skipped);
    const skippedReading = await accept('', mutant);
    assert.throws(() => check(skippedReading), /missing x86_64 comparison/);
    for (const fault of ['x86-missing', 'x86-changed']) {
      const bad = await accept(fault);
      assert.notEqual(bad.code, 0, `${fault} mutation was accepted`);
    }
    for (const fault of ['compiler', 'optimized']) {
      const bad = await accept(fault);
      assert.notEqual(bad.code, 0, `${fault} mutation was accepted`);
      assert.match(bad.text, /hashes first differ/);
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('with --histories every leg runs the drive saved and loaded back and started again, and a history that differs on any leg is refused', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'game-architecture-histories-')), driver = resolve('game/scripts/architectures');
  const script = async (name, text) => writeFile(join(dir, name), '#!/bin/sh\n' + text, { mode: 0o755 });
  const pins = 'echo "$leg $history" >> "$TRACE"\nif [ "$FAULT" = "$leg $history" ]; then echo "0 0x9999 0x5678"; else echo "0 0x1234 0x5678"; fi\n';
  try {
    await script('cargo', `case "$*" in *--target*x86_64*) leg=x86_64-apple-darwin;; *) leg=arm64;; esac
      history=$(printf '%s\\n' "$*" | sed -n 's/.* -- \\([a-z]*\\) .*/\\1/p')
      [ "$history" != write ] || exit 0\n${pins}`);
    await script('bun', `case "$1" in */artifact.mjs) printf '%s\\n' "$MODULE"; exit 0;; */optimizer.mjs) exit 0;; esac
      case "$2" in *optimized.wasm) leg=wasm32-optimized;; *) leg=wasm32;; esac
      history=\${4:-run}\n${pins}`);
    await script('uname', 'echo arm64\n');
    await script('arch', '[ "$*" = "-x86_64 /usr/bin/true" ]\n');
    const legs = ['arm64', 'x86_64-apple-darwin', 'wasm32', 'wasm32-optimized'], histories = ['loaded', 'restarted'];
    const run = async (fault, args = ['--histories'], path = driver) => {
      const trace = join(dir, 'trace'), module = join(dir, 'module.wasm');
      await writeFile(trace, '');
      await writeFile(module, 'module');
      const child = Bun.spawn(['sh', path, ...args, 'fixture', 'drive'], { stdout: 'pipe', stderr: 'pipe', env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, TRACE: trace, FAULT: fault, MODULE: module } });
      const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
      return { code, out, err, ran: (await readFile(trace, 'utf8')).trim().split('\n').sort() };
    };
    const whole = legs.flatMap(leg => ['run', ...histories].map(history => `${leg} ${history}`)).sort();
    const check = good => {
      assert.equal(good.code, 0, good.err);
      assert.deepEqual(good.ran, whole);
      assert.equal(good.out, `0 0x1234 0x5678\narchitecture-status ran-and-agreed=${legs.join(',')} did-not-run=none\nhistory-status ran-and-agreed=uninterrupted,loaded,restarted on-each-of=${legs.join(',')}\n`);
    };
    check(await run(''));
    // Without the option a proof is what it was: one history a leg, and no line of histories.
    const plain = await run('', []);
    assert.deepEqual([plain.code, plain.ran, plain.out.includes('history-status')], [0, legs.map(leg => `${leg} run`).sort(), false]);
    // Seeded: a loaded continuation, or a fresh start, that gives other pins on one leg.
    for (const leg of legs) for (const history of histories) {
      const bad = await run(`${leg} ${history}`);
      assert.notEqual(bad.code, 0, `${history} on ${leg} was accepted`);
      assert(bad.err.startsWith(`the ${history} history differs from the uninterrupted one on ${leg}\nuninterrupted:\n0 0x1234 0x5678\n${history}:\n0 0x9999 0x5678\n`), bad.err);
    }
    // Seeded: the script with its histories left out runs one a leg, which the reading above refuses.
    const source = await readFile(driver, 'utf8'), skipped = source.replace("histories='loaded restarted'", 'histories=');
    assert.notEqual(skipped, source);
    await writeFile(join(dir, 'skipped-histories'), skipped);
    const one = await run('', ['--histories'], join(dir, 'skipped-histories'));
    assert.throws(() => check(one), /Expected values to be strictly deep-equal/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('the architecture status self-check refuses helpers changed to accept everything', async () => {
  const original = await readFile('game/scripts/architectures', 'utf8');
  const run = async source => {
    const dir = await mkdtemp(join(tmpdir(), 'game-architecture-status-'));
    const script = join(dir, 'architectures');
    try {
      await writeFile(script, source, { mode: 0o755 });
      return await Bun.spawn(['sh', script, '--status-test'], { stdout: 'pipe', stderr: 'pipe' }).exited;
    } finally { await rm(dir, { recursive: true, force: true }); }
  };
  assert.equal(await run(original), 0);
  for (const helper of ['status_valid', 'x86_ran', 'x86_agrees']) {
    const seeded = original.replace(new RegExp(`${helper}\\(\\) \\{[\\s\\S]*?\\n\\}`), `${helper}() { return 0;\n}`);
    assert.notEqual(seeded, original, `${helper} seed changes the helper`);
    assert.notEqual(await run(seeded), 0, `${helper} accepting everything passed its self-check`);
  }
});

test('the development architecture digest retains its unsigned high bit', async () => {
  const source = await readFile('game/fixtures/plant-life/scripts/three-architectures', 'utf8');
  const expression = source.match(/console\.log\(("0x"\+.*?)\);'/)[1];
  const check = text => assert.equal(new Function('e', `return ${text}`)({ session_new: () => 1, development_hash: () => -1n }), '0xffffffffffffffff');
  check(expression);
  const signed = expression.replace('BigInt.asUintN(64, ', '(');
  assert.notEqual(signed, expression);
  assert.throws(() => check(signed), /strictly equal/);
});
