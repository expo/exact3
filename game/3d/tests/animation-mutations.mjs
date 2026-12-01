import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';

// Run alone: each seed changes the production source, keeps the workload,
// and must fail its acceptance assertion before the source is restored.
const source = 'game/3d/src/animate.rs', draw = 'game/3d/src/animate_upload.rs';
const state = name => ['animation_states', name, false];
const law = ['animated', 'palette_work_follows_playing_instances_and_views_share_composition', true];
const cases = [
  ['socket-raw-endpoint', ['sockets', 'turning_parented_socket_uses_admitted_endpoints', false],
    ['game/3d/src/socket_motion.rs', 'let pose = pose.admitted();', '']],
  ['socket-mirror-smoke-y', ['socket_mirrors', 'host_and_socket_mirror_one_axis', false],
    ['game/3d/src/lit.wgsl', '(s.y < 0.0)', 'false']],
  ['socket-mirror-y', ['socket_mirrors', 'host_and_socket_mirror_all_scale_signs', true],
    ['game/3d/src/lit.wgsl', '(s.y < 0.0)', 'false']],
  ['socket-mirror-zero', ['socket_mirrors', 'host_and_socket_mirror_all_scale_signs', true],
    ['game/3d/src/lit.wgsl', '(s.y < 0.0)', '(s.y <= 0.0)']],
  ['socket-child-uncounted', ['socket_work', 'one_host_discovers_each_child_once_while_playing_and_moving', false],
    ['game/3d/src/socket_draw.rs', 's.palettes.borrow_mut().work.socket_candidates += 1;', '']],
  ['socket-child-twice', ['socket_work', 'one_host_discovers_each_child_once_while_playing_and_moving', false],
    ['game/3d/src/socket_draw.rs', '.filter(|key| s.playing.binary_search(key).is_err())', '']],
  ['socket-unused-lighting', ['lib', 'lamps::tests::ordinary_lamps_install_only_the_ordinary_table', false],
    ['game/3d/src/lamps.rs', 'socket_frame: None,', 'socket_frame: Some(|lamps, at, out, shadows, socket| lamps.frame_with::<true>(at, out, shadows, socket)),']],
  ['socket-lamps-before', ['lib', 'lamps::tests::lamps_before_sockets_are_refused', false],
    ['game/3d/src/animate.rs', 'if solids.lamps.is_some() {', 'if false {']],
  ['socket-lamps-after', ['lib', 'lamps::tests::ordinary_lamps_on_sockets_are_refused_before_installing_hooks', false],
    ['game/3d/src/lamps.rs', 'assert!(!self.sockets(), "A-socket-lamps: use socket_lamps()");', '']],
  ['socket-lamps-missing', ['lib', 'lamps::tests::socket_lamps_require_sockets_before_installing_hooks', false],
    ['game/3d/src/lamps.rs', '            self.sockets(),', '            true,']],
  ['socket-lamps-table', ['lib', 'lamps::tests::socket_lamps_install_only_the_socket_table', false],
    ['game/3d/src/lamps.rs', 'self.lamps = Some((Lamps::default(), &SOCKET_HOOKS));', 'self.lamps = Some((Lamps::default(), &HOOKS));']],
  ['socket-lamps-ordinary-frame', ['lib', 'lamps::tests::socket_lamps_install_only_the_socket_table', false],
    ['game/3d/src/lamps.rs', 'frame: |_, _, _, _| debug_assert!(false, "A-socket-lamps-frame: use the socket frame"),', 'frame: HOOKS.frame,']],
  ['socket-lamps-frame-dispatch', ['sockets', 'the_carried_light_is_clustered_and_lights_pixels_under_the_hand', true],
    ['game/3d/src/socket_motion.rs', '        (hooks.socket_frame.expect("socket lamp hooks"))(', '        (hooks.frame)(lamps, at, out, splits);\n        (hooks.socket_frame.expect("socket lamp hooks"))(']],
  ['socket-unused-pipelines', ['pipeline_counts', 'model_capabilities_register_only_their_pipelines', false],
    ['game/3d/src/model_draw.rs', 'if !a.motion.animation().borrow().sockets() {\n            return;\n        }', '']],
  ['socket-forgotten-pending', ['socket_work', 'forgotten_views_leave_no_pending_socket_keys', false],
    ['game/3d/src/socket_motion.rs', '                self.pending.retain(|k| k != &key);', '']],
  ['socket-blended-stand', ['socket_fallbacks', 'a_blended_stand_in_is_hidden_and_refused', true],
    ['game/3d/src/socket_motion.rs', 'self.rows[i].stand_blended = blended;', 'self.rows[i].stand_blended = false;']],
  ['socket-blended', ['socket_blended', 'crossing_blended_sockets_are_refused_until_frame_depth_order_is_supported', true],
    ['game/3d/src/socket_motion.rs', 'record.material(material).expect("checked material").flags & 3 == 2', 'false']],
  ['socket-unrelated-scan', ['socket_work', 'unrelated_playing_models_and_moving_solids_add_no_socket_work', true],
    ['game/3d/src/socket_draw.rs', 'let mut candidates = Vec::new();', 'let mut candidates = Vec::new(); { let mut p = s.palettes.borrow_mut(); for n in 0..p.playing.len() { std::hint::black_box(&p.instances[p.playing[n]]); p.work.socket_candidates += 1; } }']],
  ['socket-retained-movers', ['socket_work', 'a_thousand_retired_solids_leave_no_host_or_moving_entries', true],
    ['game/3d/src/socket_motion.rs', /fn pose\(&mut self, key: Key, pose: Pose, tick: Tick, reset: bool\) \{\n        let Ok\(at\) = self.hosts.binary_search_by\(\|h\| h.key.cmp\(&key\)\) else \{\n            return;\n        \};/, 'fn pose(&mut self, key: Key, pose: Pose, tick: Tick, reset: bool) { let at = self.host(key.clone());']],
  ['socket-last-child', ['socket_work', 'only_named_hosts_are_retained', false],
    ['game/3d/src/socket_motion.rs', 'if self.hosts[at].children.is_empty() {', 'if self.hosts[at].children.is_empty() && self.hosts[at].model.is_none() {']],
  ['socket-placeholder', ['socket_fallbacks', 'placeholders_and_stand_ins_follow_or_hide_with_the_socket', true],
    ['game/3d/src/socket_motion.rs', '"model_missing_vertex" => "socket_missing_vertex",', '"model_missing_vertex" => return original,']],
  ['socket-stand', ['socket_fallbacks', 'placeholders_and_stand_ins_follow_or_hide_with_the_socket', true],
    ['game/3d/src/socket_motion.rs', '"lit_vertex" => "socket_stand_vertex",', '"lit_vertex" => return original,']],
  ['socket-capacity', ['socket_fallbacks', 'a_socket_over_capacity_is_hidden_and_names_the_reservation_fix', true],
    ['game/3d/src/sockets.wgsl', 'vec4f(-1.0)', 'vec4f(0.0)']],
  ['socket-playback-refresh', ['socket_changes', 'playback_changes_refresh_the_socket_before_any_report', true],
    ['game/3d/src/socket_motion.rs', 'for (owner, _) in c.of::<Animate>() {', 'for (owner, _) in c.of::<Animate>().filter(|_| false) {']],
  ['socket-flip', ['socket_changes', 'a_mirrored_host_keeps_pixels_report_and_light_at_its_wrist', true],
    ['game/3d/src/socket_motion.rs', 'h.before,\n                        h.now,', 'h.now,\n                        h.now,']],
  ['cleanup-moving', ['animation_ticks', 'a_finished_clock_releases_its_frame_deadline', false],
    [draw, 'let drawn = &mut p.views[n].drawn[i];', 'let drawn = &mut p.views[n].drawn[i]; if drawn.is_some() && *drawn != key { out.moving(); }']],
  ['socket-host', ['sockets', 'a_replaced_or_despawned_host_never_leaves_a_stale_socket', false],
    ['game/3d/src/socket_motion.rs', 'found.is_none().then_some("A-socket-host")', 'None']],
  ['socket-model', ['sockets', 'socket_faults_hide_the_attachment_and_name_the_fix', false],
    ['game/3d/src/socket_motion.rs', 'Some(Err("A-socket-motion"))', 'None']],
  ['socket-model-replaced', ['sockets', 'a_replaced_or_despawned_host_never_leaves_a_stale_socket', false],
    ['game/3d/src/socket_motion.rs', /self\.hosts\[host\]\.model = model;\s+self\.invalidate\(&key\);/, 'self.hosts[host].model = model;']],
  ['socket-name-cached', ['sockets', 'socket_work_follows_moving_hosts_and_views_share_the_row', true],
    ['game/3d/src/socket_motion.rs', 'if self.rows[i].node.is_none() {', 'if true {']],
  ['socket-offset', ['sockets', 'a_socket_offset_is_part_of_its_reported_world_row', false],
    ['game/3d/src/socket_motion.rs', '.times(Matrix::of(self.rows[i].look.offset))', '']],
  ['socket-offset-invalid', ['sockets', 'socket_faults_hide_the_attachment_and_name_the_fix', false],
    ['game/3d/src/socket_motion.rs', 'let error = if !finite {', 'let error = if false {']],
  ['socket-world-host', ['sockets', 'a_view_socket_can_follow_a_world_host', false],
    ['game/3d/src/socket_motion.rs', 'host.0.is_some() && host.0 != key.0', 'host.0 != key.0']],
  ['socket-own-skin', ['sockets', 'a_socketed_model_can_play_its_own_skin', true],
    ['game/3d/src/socket_draw.rs', '"socket_point(socket, pose, deformation.position)"', '"socket_point(socket, pose, select(deformation.position, at, socket.flag.x > 0.0))"']],
  ['socket-tick-pixels', ['sockets', 'the_socket_draws_at_the_reported_wrist', true],
    ['game/3d/src/socket_motion.rs', 'p.evaluate(n, time);', 'p.evaluate(n, (time.0, 1.0));']],
  ['socket-chord-pixels', ['sockets', 'the_socket_draws_at_the_reported_wrist', true],
    ['game/3d/src/socket_motion.rs', '.times(instance.rows[node as usize])', '.times(Matrix::of(Pose { translation: Vec3::new(1.0 - time.1, time.1, 0.0), ..Pose::IDENTITY }))']],

  ['socket-tick', ['sockets', 'the_socket_report_is_at_the_interpolated_wrist', false],
    ['game/3d/src/socket_motion.rs', 'p.evaluate(n, time);', 'p.evaluate(n, (time.0, 1.0));']],
  ['socket-chord', ['sockets', 'the_socket_report_is_at_the_interpolated_wrist', false],
    ['game/3d/src/socket_motion.rs', '.times(instance.rows[node as usize])', '.times(Matrix::of(Pose { translation: Vec3::new(1.0 - time.1, time.1, 0.0), ..Pose::IDENTITY }))']],
  ['socket-light-tick', ['sockets', 'the_carried_light_is_clustered_and_lights_pixels_under_the_hand', true],
    ['game/3d/src/socket_motion.rs', 'self.evaluate(&(scope, owner.clone()), time)', 'self.evaluate(&(scope, owner.clone()), (time.0, 1.0))']],
  ['socket-every-row', ['sockets', 'socket_work_follows_moving_hosts_and_views_share_the_row', true],
    ['game/3d/src/socket_draw.rs', 'let mut candidates = Vec::new();', 'let mut candidates = s.rows.iter().map(|r| r.key.clone()).collect::<Vec<_>>();'],
    ['game/3d/src/socket_motion.rs', 'if self.rows[i].sampled == Some(sampled) {', 'if false {']],
  ['socket-steady-write', ['sockets', 'resting_socket_crowds_compose_and_write_nothing', true],
    ['game/3d/src/socket_draw.rs', 'if out.fresh() {', 'if true {']],
  ['socket-scope', ['sockets', 'socket_faults_hide_the_attachment_and_name_the_fix', false],
    ['game/3d/src/socket_motion.rs', 'host.0.is_some() && host.0 != key.0', 'false']],
  ['socket-chain', ['sockets', 'socket_faults_hide_the_attachment_and_name_the_fix', false],
    ['game/3d/src/socket_motion.rs', 'self.find(&host).is_ok()', 'false']],
  ['socket-cycle', ['sockets', 'socket_faults_hide_the_attachment_and_name_the_fix', false],
    ['game/3d/src/socket_motion.rs', 'host == *key', 'false']],
  ['socket-name', ['sockets', 'socket_faults_hide_the_attachment_and_name_the_fix', false],
    ['game/3d/src/socket_motion.rs', '.ok_or("A-socket-name")', '.or(Some(0)).ok_or("A-socket-name")']],

  ['no-deadline', ['animation_ticks', 'a_repeating_clock_requests_frames_before_it_is_evaluated', false],
    [source, '        r.deadline();', '']],
  ...['a_finished_clock_releases_its_frame_deadline', 'a_zero_rate_clock_holds_no_frame_deadline'].map(test =>
    ['deadline-held-' + test, ['animation_ticks', test, false],
      [source, '        [None, Some(view)]', '        return Some(Tick(u64::MAX));\n        [None, Some(view)]']]),
  ['previous-veto', ['animation_ticks', 'a_replaced_models_missing_old_clip_cannot_veto_the_current_pose', false],
    [source, 'instance.error[side].get_or_insert("A-animate-clip");', 'instance.error = [Some("A-animate-clip"); 2];']],
  ...[
    'a_finished_clip_stays_at_its_endpoint_and_settles',
    'rate_zero_retires_the_old_moving_interval',
    'a_loop_first_seen_in_its_repeating_state_still_moves',
    'a_loop_retires_an_earlier_distinct_interval',
    'one_half_phase_frame_per_tick_still_turns_the_pair',
    'two_ticks_between_frames_retire_the_finished_interval',
  ].map(test => ['tick-held-' + test, ['animation_ticks', test, false],
    ['game/3d/src/animate_clock.rs', 'if tick <= self.tick {', 'if true {']]),
  ['playback-lost', state('replacing_only_the_model_keeps_its_playback'), [source, /clips: self\s*\.playback[\s\S]*?\.map\(\|n\| self\.playback\[n\]\.1\),/, 'clips: None,']],
  ['tint-paired', state('a_tint_edit_does_not_pair_or_compose_a_paused_instance'), [source, 'if changed || instance.model != model {', 'if true {']],
  ['new-owner-forward', state('a_new_owner_holds_its_clock_until_the_next_tick'), ['game/3d/src/animate_clock.rs', '_ => (self.current, 0.0, 1),', '_ => (self.current, phase, 1),']],
  ['clock-ahead', state('the_last_tick_supplies_the_limb_interval_and_its_endpoint'), ['game/3d/src/animate_clock.rs', '(previous, phase, 0)', '(self.current, phase, 1)']],
  ['pause-ignored', state('a_paused_world_freezes_playback_and_settles'), [draw, '            p.evaluate(i, time);', '            p.evaluate(i, time); out.moving();']],
  ['mirrored-facing-ignored', ['animation_pixels', 'mirrored_binding_faces_and_shadows_match_the_hostless_evaluator', true], ['game/3d/src/animate.wgsl', 'u32(binding.z < 0.0 && outward < 0.0)', '0u']],
  ['mixed-facing', ['animation_pixels', 'mixed_joint_facing_uses_rasterized_winding_in_colour_and_depth', true], ['game/3d/src/animate.wgsl', 'binding.z < 0.0 && outward < 0.0', 'outward < 0.0']],
  ['capacity-alias', ['animation_states', 'the_excess_instance_draws_rest_in_its_own_place', true], [source, 'return Some(self.capacity + model as u32);', 'return Some(0);']],
  ['capacity-panics', state('excess_instances_keep_a_fallback_and_other_instances'), [source, 'return Some(self.capacity + model as u32);', 'panic!("capacity seed");']],
  ['reservation-panics', state('zero_and_overflowing_reservations_refuse_before_allocation'), [source, 'return Err("A-animate-capacity");', 'panic!("reservation seed");']],
  ['reused-slot', state('a_freed_slot_cannot_enter_another_views_frame'),
    [source, /                for view in &mut self.views \{[\s\S]*?\n                \}\n            \}\n            return None;/, '            }\n            return None;'],
    [draw, /if p.instances\[i\]\s*\.as_ref\(\)\s*\.is_none_or\(\|s\| s.scope.is_some_and\(\|id\| id != at.view\)\)/, 'if p.instances[i].is_none()']],
  ['every-instance-composed', law,
    [source, 'if instance.sampled == Some(key) {', 'if false {'],
  ],
  ['unused-node-rows', ['animated', 'a_dirty_crowd_writes_only_consumed_rows_in_one_run', true], [source, 'binding.weights == u32::MAX && binding.node == node', 'binding.node == node']],
  ['split-palette-write', ['animated', 'a_dirty_crowd_writes_only_consumed_rows_in_one_run', true], [draw, 'out.write(12, start, &p.staged[start as usize..end as usize]);', 'out.write(12, start, &p.staged[start as usize..end as usize]); out.write(12, start, &p.staged[start as usize..end as usize]);']],
];
const selected = process.argv[2];
for (const [name, [target, test, ignored], ...edits] of cases.filter(c => !selected || selected.split(",").includes(c[0]) || selected.endsWith("*") && c[0].startsWith(selected.slice(0, -1)))) {
  const originals = new Map();
  try {
    for (const [path, from, to] of edits) {
      const text = await readFile(path, 'utf8');
      if (!originals.has(path)) originals.set(path, text);
      assert.equal(text.split(from).length, 2, `${name}: mutation must match exactly once`);
      await writeFile(path, text.replace(from, to));
    }
    const filter = target === 'lib' ? test : `${target}::${test}`;
    const child = Bun.spawn(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', ...(target === 'lib' ? ['--lib'] : ['--test', 'suite']), filter, '--', '--exact', ...(ignored ? ['--ignored'] : []), '--nocapture'], {
      env: { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' }, stdout: 'pipe', stderr: 'pipe',
    });
    const [stdout, stderr, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
    assert.notEqual(code, 0, `${name}: seed escaped`);
    assert(stdout.includes(`test ${filter} ... FAILED`), `${name}: no acceptance failure\n${stdout}\n${stderr}`);
    const refusal = /panicked at [^\n]+\n([^\n]+)/.exec(stderr)?.[1] ?? 'acceptance assertion';
    console.log(`${name}: refused by ${test}: ${refusal}`);
  } finally {
    for (const [path, text] of originals) await writeFile(path, text);
  }
}
