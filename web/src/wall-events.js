let timer;
function schedule() {
  clearTimeout(timer);
  if (hidden || document.hidden || !r.isConnected) return;
  timer = setTimeout(() => { platformSample(); schedule(); }, 60000 - Date.now() % 60000);
}
function changed() {
  if (!document.hidden && !document.prerendering) platformChanged();
  schedule();
}
function pause() { clearTimeout(timer); }
addEventListener('focus', changed);
addEventListener('pagehide', pause);
addEventListener('pageshow', changed);
document.addEventListener('visibilitychange', changed);
schedule();
function stop() {
  pause();
  removeEventListener('focus', changed);
  removeEventListener('pagehide', pause);
  removeEventListener('pageshow', changed);
  document.removeEventListener('visibilitychange', changed);
}
