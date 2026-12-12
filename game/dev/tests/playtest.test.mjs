import { describe, expect, test } from 'bun:test';
import { subscribe } from '../page.mjs';
import { tune } from '../serve.mjs';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { buildRequest, parsePlaytestArgs, runBinRequests, runLiveRequest } from '../playtest.mjs';
import { stageReload, verifyCandidateReload } from '../reload.mjs';

describe('playtest CLI & live dev-host hook (LLP 1183.027)', () => {
  test('parses CLI verbs and enforces live capability matrix', async () => {
    expect(buildRequest(['pause'])).toEqual({ op: 'clock', mode: 'held' });
    expect(buildRequest(['resume'])).toEqual({ op: 'clock', mode: 'live' });
    expect(buildRequest(['step', '12'])).toEqual({ op: 'step', ticks: 12 });
    expect(buildRequest(['input', 'tap', 'jump', '2'])).toEqual({
      op: 'input',
      kind: 'tap',
      action: 'jump',
      hold_ticks: 2,
    });
    expect(buildRequest(['input', 'reset-input', '1'])).toEqual({
      op: 'input',
      kind: 'reset_input',
      player: 1,
    });
    expect(buildRequest(['input', 'reset_input'])).toEqual({
      op: 'input',
      kind: 'reset_input',
    });
    expect(buildRequest(['input', 'drag', '{"from":[10,20],"to":[50,60],"steps":3}'])).toEqual({
      op: 'input',
      kind: 'drag',
      from: [10, 20],
      to: [50, 60],
      steps: 3,
    });
    expect(buildRequest(['input', 'flick', '{"from":[0,0],"velocity_px_s":[600,0],"duration_ms":100}'])).toEqual({
      op: 'input',
      kind: 'flick',
      from: [0, 0],
      velocity_px_s: [600, 0],
      duration_ms: 100,
    });
    expect(buildRequest(['input', 'detent-drag', '{"from":[50,0],"to":[50,300],"steps":4,"hold_ticks":2}'])).toEqual({
      op: 'input',
      kind: 'detent_drag',
      from: [50, 0],
      to: [50, 300],
      steps: 4,
      hold_ticks: 2,
    });
    expect(parsePlaytestArgs(['--bin', 'game', '--gesture-id', 'lp-1', 'input', 'longpress', '{"at":[40,40],"hold_ticks":12}']).request).toEqual({
      op: 'input',
      kind: 'longpress',
      at: [40, 40],
      hold_ticks: 12,
      gesture_id: 'lp-1',
    });
    expect(parsePlaytestArgs(['--bin', 'game', '--gesture-id', 'g-1', 'input', 'press', 'jump', '0']).request).toEqual({
      op: 'input',
      kind: 'press',
      action: 'jump',
      player: 0,
      gesture_id: 'g-1',
    });
    expect(parsePlaytestArgs(['--url', 'http://127.0.0.1:8000', '--token', 't', 'observe', 'state,facts'])).toMatchObject({
      mode: 'url',
      token: 't',
      request: { op: 'observe', mask: ['state', 'facts'] },
    });

    const refused = await runLiveRequest({
      url: 'http://127.0.0.1:8000',
      token: 't',
      request: { op: 'export_drive' },
    });
    expect(refused.status).toBe(400);
    expect(refused.json.ok).toBe(false);
    expect(refused.json.refused).toBe('unsupported_in_live_mode');
    expect(refused.json.phase).toBe('validate');
    expect(refused.json.may_have_applied).toBe(false);
  });

  test('serve.mjs /tune/playtest requires X-Tune-Token (auth enforced)', async () => {
    const handler = tune({ revision: 0, describe: () => ({}) }, {
      token: 'secret-tok',
      origin: 'http://127.0.0.1:8000',
      playtest: body => ({ ok: true, tick: '5', data: { got: body.op } }),
    });
    const noTok = await handler(new Request('http://127.0.0.1:8000/tune/playtest', {
      method: 'POST',
      headers: { Origin: 'http://127.0.0.1:8000', 'Content-Type': 'application/json' },
      body: JSON.stringify({ op: 'step', ticks: 1 }),
    }));
    expect(noTok.status).toBe(403);

    const withTok = await handler(new Request('http://127.0.0.1:8000/tune/playtest', {
      method: 'POST',
      headers: {
        Origin: 'http://127.0.0.1:8000',
        'X-Tune-Token': 'secret-tok',
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ op: 'step', ticks: 1 }),
    }));
    expect(withTok.status).toBe(200);
    expect(await withTok.json()).toEqual({ ok: true, tick: '5', data: { got: 'step' } });
  });

  test('page.mjs playtest listener freezes clock, steps, checkpoints, and restores sequentially', async () => {
    let tick = 0;
    let clockMode = 'live';
    const listeners = new Map();
    const answers = [];
    const game = {
      development: async () => ({ ok: true, tick: String(tick) }),
      clock: async mode => { clockMode = mode; },
      advance: async n => { tick += n; },
      draw: async () => {},
      state: async () => ({ tick, clockMode }),
      save: async () => new Uint8Array([tick]),
      load: async bytes => { tick = bytes[0]; },
    };
    const win = { game, addEventListener: () => {} };
    const source = {
      addEventListener: (ev, fn) => listeners.set(ev, fn),
      close: () => {},
    };
    await subscribe(win, () => source, () => {}, async body => { answers.push(body); });

    const fire = (id, request) => listeners.get('playtest')({
      data: JSON.stringify({ id, request }),
    });
    fire('1', { op: 'clock', mode: 'held' });
    fire('2', { op: 'step', ticks: 4 });
    fire('3', { op: 'checkpoint', name: 'cp1' });
    fire('4', { op: 'step', ticks: 10 });
    fire('5', { op: 'restore', name: 'cp1' });
    fire('6', { op: 'export_drive' });

    await new Promise(r => setTimeout(r, 30));
    expect(answers.map(a => [a.id, a.ok, a.tick])).toEqual([
      ['1', true, '0'],
      ['2', true, '4'],
      ['3', true, '4'],
      ['4', true, '14'],
      ['5', true, '4'],
      ['6', false, undefined],
    ]);
    expect(clockMode).toBe('held');
    expect(answers[5].message).toContain('unsupported_in_live_mode');
  });

  test('runBinRequests streams persistent JSONL batch over stdio', async () => {
    const script = "const t=await new Response(Bun.stdin.stream()).text();for(const l of t.trim().split('\\n'))if(l)console.log(JSON.stringify({ok:true,op:JSON.parse(l).op}));";
    const res = await runBinRequests({
      bin: [process.execPath, '-e', script],
      requests: [{ op: 'observe' }, { op: 'step', ticks: 5 }],
    });
    expect(res.code).toBe(0);
    expect(res.lines).toEqual([
      { ok: true, op: 'observe' },
      { ok: true, op: 'step' },
    ]);
  });
});


describe('LLP 1226.003 playtest interop verbs and LLP 1183.009 O8/O10/O11/O16 staged reload', () => {
  test('buildRequest parses export-capsule, replay-capsule, verify-held-save, and pick-pixel', () => {
    expect(buildRequest(['export-capsule'])).toEqual({ op: 'export_capsule' });
    expect(buildRequest(['export-save'])).toEqual({ op: 'export_save' });
    expect(buildRequest(['replay-capsule', 'AAAA'])).toEqual({ op: 'replay_capsule', capsule_b64: 'AAAA' });
    expect(buildRequest(['replay-capsule', 'AAAA', 'BBBB'])).toEqual({
      op: 'replay_capsule',
      capsule_b64: 'AAAA',
      baseline_capsule_b64: 'BBBB',
    });
    expect(buildRequest(['verify-held-save', 'BBBB', '4'])).toEqual({
      op: 'verify_held_save',
      save_b64: 'BBBB',
      ticks: 4,
    });
    expect(buildRequest(['pick-pixel', '12', '8', '0'])).toEqual({
      op: 'pick_pixel',
      x: 12,
      y: 8,
      view: 0,
    });
  });

  test('stageReload commits continued, restored, and valid restarted candidates after O8 first-draw gate', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'exact-reload-1226-'));
    try {
      for (const [outcome, refusal] of [
        ['continued', null],
        ['restored', null],
        ['restarted', 'held save identity incompatible; cleanly restarted (O10/O11)'],
      ]) {
        const activePath = join(dir, `${outcome}.artifact`);
        const stageDir = join(dir, `stage-${outcome}`);
        await writeFile(activePath, 'v1-active');
        let drewOutcome = null;
        const res = await stageReload({
          activePath,
          stageDir,
          heldCapsule: 'CAPSULE_V1_INTACT',
          build: async staged => {
            await writeFile(staged, `v2-${outcome}`);
            return { ok: true };
          },
          verifyPreflight: async () => ({ ok: true, outcome, refusal }),
          verifyFirstDraw: async (_staged, pre) => {
            drewOutcome = pre.outcome;
            return { ok: true, frameDrawn: true };
          },
        });
        expect(res.ok).toBe(true);
        expect(res.swapped).toBe(true);
        expect(res.outcome).toBe(outcome);
        expect(res.refusal).toBe(refusal);
        expect(drewOutcome).toBe(outcome);
        expect(await readFile(activePath, 'utf8')).toBe(`v2-${outcome}`);
      }
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  test('failed O8 first-draw, candidate crash, or candidate hang aborts swap and preserves activePath + original capsule (O16)', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'exact-reload-o16-'));
    const heldCapsule = 'ORIGINAL_HELD_CAPSULE_B64';
    try {
      // 1. Failed first-draw gate (O8)
      const active1 = join(dir, 'active1.artifact');
      await writeFile(active1, 'v1-bytes-untouched');
      const failDraw = await stageReload({
        activePath: active1,
        stageDir: join(dir, 'stage1'),
        heldCapsule,
        build: async staged => { await writeFile(staged, 'v2-bad-draw'); return { ok: true }; },
        verifyPreflight: async () => ({ ok: true, outcome: 'continued', refusal: null }),
        verifyFirstDraw: async () => ({ ok: false, message: 'pipeline fault on first draw' }),
      });
      expect(failDraw.ok).toBe(false);
      expect(failDraw.swapped).toBe(false);
      expect(failDraw.stage).toBe('first_draw');
      expect(failDraw.resumeHeld).toBe(true);
      expect(failDraw.preservedCapsule).toBe(heldCapsule);
      expect(await readFile(active1, 'utf8')).toBe('v1-bytes-untouched');

      // 2. Candidate crash in verifyCandidateReload
      const active2 = join(dir, 'active2.artifact');
      await writeFile(active2, 'v1-bytes-untouched');
      const crashRes = await stageReload({
        activePath: active2,
        stageDir: join(dir, 'stage2'),
        heldCapsule,
        build: async staged => { await writeFile(staged, 'v2-crash'); return { ok: true }; },
        verifyPreflight: async () => verifyCandidateReload({
          bin: [process.execPath, '-e', 'process.exit(2);'],
          saveB64: 'AAAA',
          timeoutMs: 2000,
        }),
        verifyFirstDraw: async () => { throw new Error('must not reach first draw after crash'); },
      });
      expect(crashRes.ok).toBe(false);
      expect(crashRes.swapped).toBe(false);
      expect(crashRes.stage).toBe('preflight');
      expect(crashRes.preflight.reason).toBe('crash');
      expect(crashRes.resumeHeld).toBe(true);
      expect(crashRes.preservedCapsule).toBe(heldCapsule);
      expect(await readFile(active2, 'utf8')).toBe('v1-bytes-untouched');

      // 3. Candidate hang killed by timeoutMs in verifyCandidateReload
      const active3 = join(dir, 'active3.artifact');
      await writeFile(active3, 'v1-bytes-untouched');
      const hangRes = await stageReload({
        activePath: active3,
        stageDir: join(dir, 'stage3'),
        heldCapsule,
        build: async staged => { await writeFile(staged, 'v2-hang'); return { ok: true }; },
        verifyPreflight: async () => verifyCandidateReload({
          bin: [process.execPath, '-e', 'setInterval(() => {}, 1000);'],
          saveB64: 'AAAA',
          timeoutMs: 150,
        }),
      });
      expect(hangRes.ok).toBe(false);
      expect(hangRes.swapped).toBe(false);
      expect(hangRes.stage).toBe('preflight');
      expect(hangRes.preflight.reason).toBe('timeout');
      expect(hangRes.resumeHeld).toBe(true);
      expect(hangRes.preservedCapsule).toBe(heldCapsule);
      expect(await readFile(active3, 'utf8')).toBe('v1-bytes-untouched');
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});
