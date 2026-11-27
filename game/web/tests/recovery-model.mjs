// LLP 1183.000 F8. Requests are ordered; device and submission completions are
// separate inputs. Closing retires all work, including queued requests.
export const events = ['loss', 'recover-ok', 'recover-reject', 'recover-lost', 'upload-ok', 'upload-lost', 'present-ok', 'present-lost', 'suspend', 'resume', 'request-draw', 'hold', 'go-live', 'frame', 'close'];
export const started = held => ({ held, suspended: false, device: 'ok', owed: false, failures: 0, dead: false, closed: false, scheduled: !held, operation: null, active: null, queue: [] });
export const wanted = s => !s.dead && !s.closed && !s.suspended && (!s.held || s.owed);
const requests = ['suspend', 'resume', 'request-draw', 'hold', 'go-live'];
export function step(before, event, assets) {
  const s = structuredClone(before), emits = { recoveries: 0, frames: 0, uploads: 0, fatal: 0, refusals: 0 };
  const finish = () => { s.active = null; };
  const schedule = () => { s.scheduled ||= wanted(s) && s.device === 'ok'; };
  const recover = () => {
    if (s.device !== 'lost' || !wanted(s)) return false;
    if (++s.failures === 5) { s.dead = true; s.scheduled = false; emits.fatal++; emits.refusals += Number(requests.includes(s.active)); finish(); return false; }
    s.operation = 'recover'; emits.recoveries++; return true;
  };
  const present = () => {
    s.owed = true;
    if (s.suspended || s.device === 'lost' || s.dead) return;
    s.operation = 'present'; emits.frames++;
  };
  const recovered = () => {
    s.owed = true; schedule();
    if (s.active === 'request-draw') present();
    else finish();
  };
  const lose = () => {
    if (s.device === 'lost') return;
    s.device = 'lost'; s.scheduled = false;
    if (s.operation === 'present') { s.operation = null; finish(); }
    if (s.operation === 'upload') { s.operation = null; recover(); }
    else s.queue.push('recover');
  };
  if (event === 'close') {
    emits.refusals += s.queue.filter(e => requests.includes(e)).length + Number(requests.includes(s.active));
    s.closed = true; s.scheduled = false; s.operation = s.active = null; s.queue = [];
  } else if (requests.includes(event)) s.queue.push(event);
  else if (!s.closed && !s.dead) {
    if (event === 'loss') lose();
    if (event === 'frame') {
      if (s.scheduled) { s.scheduled = false; s.queue.push(event); }
    }
    const [kind, outcome] = event.split('-');
    if (kind === s.operation) {
      s.operation = null;
      if (kind === 'recover') {
        if (outcome === 'reject') { finish(); s.queue.push('recover'); }
        else {
          s.device = 'ok';
          if (outcome === 'lost') {
            s.device = 'lost';
            if (assets) recover();
            else { recovered(); s.scheduled = false; s.queue.push('recover'); }
          } else if (assets) { s.operation = 'upload'; emits.uploads++; }
          else recovered();
        }
      } else if (outcome === 'lost') {
        s.device = 'lost'; s.scheduled = false;
        if (kind === 'upload') recover();
        else { finish(); s.queue.push('recover'); }
      } else if (kind === 'upload') recovered();
      else { s.owed = false; s.failures = 0; if (s.active === 'frame') schedule(); finish(); }
    }
  }
  // An outstanding operation owns the queue until its completion. Retry goes
  // behind requests already received, so suspension can remove demand first.
  while (!s.operation && s.queue.length) {
    const next = s.queue.shift();
    if (s.closed || s.dead) { emits.refusals += Number(requests.includes(next)); continue; }
    s.active = next;
    if (next === 'suspend' || next === 'resume') { s.suspended = next === 'suspend'; s.scheduled = false; }
    if (next === 'hold' || next === 'go-live') { s.held = next === 'hold'; s.scheduled = false; }
    if (next === 'request-draw') s.owed = true;
    if (['recover', 'resume', 'hold', 'go-live', 'request-draw'].includes(next) && recover()) break;
    if (s.dead) continue;
    if (next === 'request-draw' || ((next === 'frame') && wanted(s) && s.device === 'ok' && (s.owed || next === 'frame'))) present();
    else if (['resume', 'hold', 'go-live'].includes(next)) schedule();
    if (!s.operation) finish();
  }
  return { state: s, emits };
}
