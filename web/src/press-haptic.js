(root, signal) => {
  root.addEventListener('pointerdown', event => {
    if (event.button !== 0 || !event.isPrimary || !navigator.vibrate) return;
    const instance = event.composedPath().find(node => node.hasAttribute?.('data-exact-inst'));
    if (instance && instance !== root) return;
    const target = event.target;
    const owner = target.closest?.('button,a,input,select,textarea,summary,[data-exact-press-owner],[data-exact-press-haptic]');
    if (!owner?.hasAttribute('data-exact-press-haptic') || !root.contains(owner) ||
        target.closest(':disabled,[disabled],[inert],[aria-disabled="true"]')) return;
    const cue = getComputedStyle(owner).getPropertyValue('--exact-press-haptic').trim();
    if (cue === 'selection') navigator.vibrate(5);
    else if (cue.startsWith('impact-')) navigator.vibrate(12);
  }, {capture: true, signal});
}
