const root = document.currentScript.parentElement;
const modifiers = {Shift:'shiftKey', Control:'ctrlKey', Alt:'altKey', Meta:'metaKey'};
let pointer = false, pointerFocus = null;
document.addEventListener('pointerdown', event => {
  pointer = true;
  if (document.activeElement?.contains(event.target)) pointerFocus = document.activeElement;
}, true);
document.addEventListener('keydown', () => { pointer = false; }, true);
document.addEventListener('focusin', event => { pointerFocus = pointer ? event.target : null; }, true);

function matches(chord, event) {
  const plus = chord === '+' || chord.endsWith('++');
  const parts = (plus ? chord.slice(0, -1).replace(/\+$/, '') : chord).split('+').filter(Boolean);
  const key = plus ? '+' : parts.pop();
  for (const [name, field] of Object.entries(modifiers)) if (parts.includes(name) !== event[field]) return false;
  if (!key || parts.some(name => !Object.hasOwn(modifiers, name))) return false;
  return (key === 'Space' ? ' ' : key === 'Plus' ? '+' : key.toLowerCase()) === event.key.toLowerCase();
}
function claim(event) {
  if (event.defaultPrevented || event.isComposing || event.getModifierState('AltGraph')) return;
  const target = event.target;
  if (!(target instanceof Element) || !root.contains(target) && target !== document.body && target !== document.documentElement) return;
  const plain = !(event.ctrlKey || event.altKey || event.metaKey || event.shiftKey);
  const field = target.isContentEditable || target.closest('input,textarea,select');
  const native = target.closest('button,summary,a[href],[role=button]');
  if (plain && native && native !== pointerFocus &&
      (event.key === 'Enter' || event.key === ' ' && native.localName !== 'a')) return;
  const modal = target.closest('dialog:modal') ?? document.activeElement?.closest('dialog:modal');
  if (!modal && document.querySelector('dialog:modal')) return;
  let hidden;
  function activate(button, chord) {
    event.preventDefault();
    if (!event.repeat || policy.repeat.includes(chord)) button.click();
  }
  for (const button of (modal ?? root).querySelectorAll('button[aria-keyshortcuts]')) {
    const chord = button.getAttribute('aria-keyshortcuts').split(/\s+/).find(chord => matches(chord, event));
    if (!chord || field && !policy.in_editors.includes(chord) || !root.contains(button) ||
        button.matches(':disabled,[aria-disabled=true]') || button.closest('[inert]')) continue;
    if (button.getClientRects().length && getComputedStyle(button).visibility === 'visible') {
      return activate(button, chord);
    }
    if (!hidden && policy.when_hidden?.includes(button.id) &&
        !button.closest('dialog:not([open]),[popover]:not(:popover-open)')) hidden = [button, chord];
  }
  if (hidden) activate(...hidden);
}
root._claimShortcut = claim;
document.addEventListener('keydown', claim);
