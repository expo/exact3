// Each source mutation must fail through the same native acceptance path.
// Sources are restored before the next mutation, including on a failed check.
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
const cases = [
  ['zero range upload', 'game/3d/src/lamps.rs', 'if lamp.range == 0.0 || scope.is_some_and(|v| v != at.view)', 'if scope.is_some_and(|v| v != at.view)', 'cluster_revision', 'positive_zero_positive_range_changes_pixels'],
  ['positive-only range', 'game/3d/src/lamps.rs', '.all(|v| v.is_finite() && *v >= 0.0),', '.all(|v| v.is_finite() && *v >= 0.0) && *range > 0.0,', 'cluster_revision', 'positive_zero_positive_range_changes_pixels'],
  ['quarter-turn refusal', 'game/3d/src/lamps.rs', 'outer <= core::f32::consts::FRAC_PI_2', 'outer < core::f32::consts::FRAC_PI_2', 'cluster_revision', 'a_quarter_turn_outer_angle_is_legal'],
  ['cone-blind score', 'game/3d/src/clusters.rs', '* cone\n', '* { let _ = cone; 1.0 }\n', 'cluster_rank', 'cone_aware_overflow_preserves_lower_index_ties'],
  ['camera keeps cells', 'game/3d/src/clusters.rs', 'let changed = self.camera != Some((at.camera, at.pixels));', 'let changed = false;', 'cluster_reference', 'every_three_event_sequence_matches_the_whole_grid'],
  ['removal keeps cells', 'game/3d/src/clusters.rs', 'self.cells[cell][n / 64] &= !(1 << (n % 64));', 'std::hint::black_box(n);', 'cluster_reference', 'every_three_event_sequence_matches_the_whole_grid'],
  ['view reuses retired storage', 'game/render-core/src/buffers.rs', 'v.view = None;', 'std::hint::black_box(v.view);', 'cluster_revision', 'a_reused_view_has_no_old_light'],
];
for (const [name, path, from, to, suite, test] of cases) {
  const source = await readFile(path, 'utf8');
  assert.equal(source.split(from).length, 2, `${name}: mutation identifies one behavior`);
  try {
    await writeFile(path, source.replace(from, to));
    const run = Bun.spawn(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--test', suite, test, '--', '--exact', '--nocapture'], {
      stdout: 'pipe', stderr: 'pipe', env: { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' },
    });
    const [stdout, stderr, code] = await Promise.all([new Response(run.stdout).text(), new Response(run.stderr).text(), run.exited]);
    assert.notEqual(code, 0, `${name}: acceptance must refuse the seed`);
    assert.match(stdout, /test result: FAILED/, `${name}: must fail its test, not compilation\n${stderr}`);
    console.log(`REFUSED ${name}: ${suite}::${test}\n${stdout}\n${stderr}`);
  } finally {
    await writeFile(path, source);
  }
}
