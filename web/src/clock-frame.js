const frameTasks = T.filter(task => task.frame);
let frameRequest = null, frameNow;
function syncFrames() {
  if (hidden || !r.isConnected || document.hidden || !frameTasks.some(task => task.k !== null)) {
    if (frameRequest !== null) cancelAnimationFrame(frameRequest);
    frameRequest = null;
    return;
  }
  if (frameRequest !== null) return;
  const request = requestAnimationFrame(() => {
    if (frameRequest !== request) return;
    frameRequest = null;
    if (hidden || !r.isConnected || document.hidden) return;
    frameNow = c.now();
    const due = frameTasks.filter(task => task.k !== null).map(task => [task, task.epoch]);
    for (const [task, epoch] of due) {
      if (task.epoch === epoch && !hidden && r.isConnected) turn(task.f);
    }
    syncFrames();
  });
  frameRequest = request;
}
document.addEventListener('visibilitychange', syncFrames);
function retireFrames() {
  document.removeEventListener('visibilitychange', syncFrames);
  if (frameRequest !== null) cancelAnimationFrame(frameRequest);
  frameRequest = null;
}
