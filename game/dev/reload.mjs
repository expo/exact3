// Staged whole-instance reload with static determinism, headless save-adoption preflight,
// live first-draw gate, and O16 abort/resume semantics (LLP 1183.009 O6-O11, O16; LLP 1226.003 D3).
import { copyFile, mkdir, rename, rm, stat } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { scanPaths } from '../scripts/determinism.mjs';
import { runBinRequests } from './playtest.mjs';

const VALID_RELOAD_OUTCOMES = new Set(['continued', 'restored', 'restarted']);

/**
 * Headless `LLP 1183.009` / `LLP 1183.008.000` preflight against a candidate playtest binary:
 * classifies `continued` | `restored` | `restarted` (surfacing save refusal on `restarted` per
 * O10/O11) and compares world state past `Section::Identity` when `baselineSaveB64` is supplied.
 * Any crash, hang (`timeoutMs`), invalid JSON, or refused budget returns `{ ok: false }`.
 */
export async function verifyCandidateReload({
  bin,
  saveB64,
  ticks = 0,
  actions = [],
  baselineSaveB64 = null,
  timeoutMs = 10_000,
}) {
  const req = {
    op: 'verify_held_save',
    save_b64: saveB64,
    ticks,
    ...(actions.length > 0 ? { actions } : {}),
    ...(baselineSaveB64 ? { baseline_save_b64: baselineSaveB64 } : {}),
  };
  let run;
  try {
    run = await runBinRequests({ bin, requests: [req], timeoutMs });
  } catch (err) {
    return {
      ok: false,
      reason: 'spawn_failed',
      message: err?.message ?? String(err),
    };
  }
  if (run.timedOut) {
    return {
      ok: false,
      reason: 'timeout',
      message: `candidate preflight hung past ${timeoutMs} ms; active instance preserved`,
      stderr: run.stderr,
    };
  }
  if (run.code !== 0 || run.lines.length === 0) {
    return {
      ok: false,
      reason: 'crash',
      code: run.code,
      stderr: run.stderr,
      message: `candidate preflight crashed (exit ${run.code}); active instance preserved`,
    };
  }
  const reply = run.lines[0];
  if (!reply || reply.ok !== true || !VALID_RELOAD_OUTCOMES.has(reply.data?.outcome)) {
    return {
      ok: false,
      reason: 'refused',
      reply,
      message: reply?.message ?? 'candidate preflight refused held-save verification',
    };
  }
  const d = reply.data;
  return {
    ok: true,
    outcome: d.outcome,
    refusal: d.refusal ?? null,
    endTick: d.end_tick,
    worldHash: d.world_hash,
    identityChanged: !!d.identity_changed,
    worldHashMatched: d.world_hash_matched ?? null,
    firstDifference: d.first_difference ?? null,
    candidateSaveB64: d.candidate_save_b64 ?? null,
  };
}

/**
 * Builds a candidate artifact into an isolated staged slot, runs static determinism checks,
 * optional headless save-adoption preflight (`continued` | `restored` | `restarted`),
 * optional retroactive replay verification, and optional `O8` live first-frame draw verification,
 * atomically swapping `activePath` only when every gate passes.
 *
 * On any failure (O16), `stagedPath` is deleted, `activePath` stays byte-unchanged, and
 * `resumeHeld: true` with `preservedCapsule` lets the held instance resume uninterrupted.
 */
export async function stageReload({
  activePath,
  stageDir,
  build,
  determinismPaths = [],
  verifyPreflight = null,
  verifyReplay = null,
  verifyFirstDraw = null,
  heldCapsule = null,
}) {
  const abort = (stage, message, extra = {}) => ({
    ok: false,
    swapped: false,
    stage,
    message,
    resumeHeld: true,
    preservedCapsule: heldCapsule,
    ...extra,
  });

  if (determinismPaths.length > 0) {
    const det = await scanPaths(determinismPaths);
    if (!det.ok) {
      return abort(
        'determinism',
        `refused reload: ${det.violations.length} determinism violation(s) found before build`,
        { violations: det.violations },
      );
    }
  }

  await mkdir(stageDir, { recursive: true });
  const token = `${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
  const stagedPath = join(stageDir, `candidate-${token}.artifact`);
  const backupPath = join(stageDir, `backup-${token}.artifact`);

  try {
    const buildResult = await build(stagedPath);
    if (buildResult && buildResult.ok === false) {
      await rm(stagedPath, { force: true });
      return abort('build', buildResult.message ?? 'candidate build failed; active instance preserved');
    }
    await stat(stagedPath);
  } catch (err) {
    await rm(stagedPath, { force: true });
    return abort('build', err?.message ?? String(err));
  }

  let preflight = null;
  if (verifyPreflight) {
    try {
      preflight = await verifyPreflight(stagedPath);
    } catch (err) {
      await rm(stagedPath, { force: true });
      return abort('preflight', err?.message ?? String(err));
    }
    if (!preflight || preflight.ok === false || !VALID_RELOAD_OUTCOMES.has(preflight.outcome)) {
      await rm(stagedPath, { force: true });
      return abort(
        'preflight',
        preflight?.message ?? 'candidate preflight failed; active instance preserved',
        { preflight },
      );
    }
  }

  let replay = null;
  if (verifyReplay) {
    try {
      replay = await verifyReplay(stagedPath, preflight);
    } catch (err) {
      await rm(stagedPath, { force: true });
      return abort('replay', err?.message ?? String(err), { preflight });
    }
    if (!replay || replay.ok === false) {
      await rm(stagedPath, { force: true });
      return abort(
        'replay',
        replay?.message ?? 'retroactive replay verification failed; active instance preserved',
        { preflight, replay },
      );
    }
  }

  let firstDraw = null;
  if (verifyFirstDraw) {
    try {
      firstDraw = await verifyFirstDraw(stagedPath, preflight);
    } catch (err) {
      await rm(stagedPath, { force: true });
      return abort('first_draw', err?.message ?? String(err), { preflight, replay });
    }
    if (!firstDraw || firstDraw.ok === false) {
      await rm(stagedPath, { force: true });
      return abort(
        'first_draw',
        firstDraw?.message ?? 'staged candidate failed first-frame draw gate (O8); active instance preserved',
        { preflight, replay, firstDraw },
      );
    }
  }

  await mkdir(dirname(activePath), { recursive: true });
  const hadActive = await stat(activePath).then(() => true, () => false);
  if (hadActive) await copyFile(activePath, backupPath);
  try {
    await rename(stagedPath, activePath);
    if (hadActive) await rm(backupPath, { force: true });
  } catch (err) {
    if (hadActive) await rename(backupPath, activePath).catch(() => {});
    await rm(stagedPath, { force: true });
    return abort('swap', err?.message ?? String(err), { preflight, replay, firstDraw });
  }

  return {
    ok: true,
    swapped: true,
    activePath,
    outcome: preflight?.outcome ?? null,
    refusal: preflight?.refusal ?? null,
    preflight,
    replay,
    firstDraw,
  };
}
