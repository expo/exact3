// Process CPU clocks use Mach ticks. proc_threadinfo reports nanoseconds.
export function perFrame({ draw, rest, pids, thread, tb }) {
  if (!Number.isFinite(tb) || tb <= 0) throw Error('invalid Mach timebase; read the system timebase again');
  if (pids?.length !== 2 || pids[0] === pids[1] || !pids.every(id => Number.isSafeInteger(id) && id > 0))
    throw Error('identify distinct renderer and GPU processes before sampling');
  if (!thread) throw Error('identify the dedicated worker before sampling');
  const counter = n => Number.isSafeInteger(n) && n >= 0;
  for (const [name, window] of [['draw', draw], ['rest', rest]]) {
    if (!Number.isFinite(window?.ms) || window.ms <= 0) throw Error(`invalid ${name} duration; repeat the window`);
    if (!Number.isSafeInteger(window.count) || window.count <= 0) throw Error(`invalid ${name} count; repeat the window`);
    for (const side of ['begin', 'end']) for (const pid of pids) {
      const row = window[side]?.[pid], where = `${name} ${side}, process ${pid}`;
      if (!row) throw Error(`missing process ${pid} at ${name} ${side}; repeat with both processes alive`);
      for (const field of ['cpu', 'ins', 'cycles']) {
        if (!counter(row[field])) throw Error(`missing or invalid ${field} at ${where}; collect a complete snapshot`);
      }
      if (pid === pids[0] && !row.threads?.[thread]) throw Error(`missing worker ${thread} at ${where}; repeat with the same worker`);
      const times = Object.values(row.threads ?? {});
      if (!times.length || !times.every(t => Array.isArray(t) && t.length === 1 && counter(t[0])))
        throw Error(`incomplete thread snapshot at ${where}; collect every thread time`);
    }
  }
  function rate(pid, field, get = row => row[field]) {
    const drawing = get(draw.end[pid]) - get(draw.begin[pid]);
    const resting = get(rest.end[pid]) - get(rest.begin[pid]);
    if (drawing < 0 || resting < 0) throw Error(`${field} for process ${pid} went backwards; sample the same process throughout`);
    if (drawing === 0) throw Error(`${field} for process ${pid} did not advance; repeat with active macOS counters`);
    return (drawing - resting * (draw.ms / rest.ms)) / draw.count;
  }
  function process(pid) {
    return {
      instructions: rate(pid, 'ins'),
      cycles: rate(pid, 'cycles'),
      us: rate(pid, 'cpu') * tb / 1000
    };
  }
  const renderer = process(pids[0]), gpu = process(pids[1]);
  const sum = {
    instructions: renderer.instructions + gpu.instructions,
    cycles: renderer.cycles + gpu.cycles,
    us: renderer.us + gpu.us
  };
  const workerUs = rate(pids[0], `worker ${thread} CPU time`, row => row.threads[thread][0]) / 1000;
  if (![...Object.values(sum), workerUs].every(Number.isFinite)) throw Error('nonfinite frame reading; repeat both windows');
  return { renderer, gpu, sum, workerUs };
}
