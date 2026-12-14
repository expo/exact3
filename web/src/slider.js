{
  const root = document.currentScript.parentElement;
  const selector = 'input[type=range][data-exact-slider-fill]';
  const paint = node => {
    if (!node.matches?.(selector)) return;
    const bound = (s, fallback) => /^-?(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$/.test(s) && Number.isFinite(+s) ? +s : fallback;
    const min = bound(node.min, 0), max = bound(node.max, 100);
    const fraction = max > min ? (node.valueAsNumber - min) / (max - min) : 0;
    node.dataset.exactRangePercent = String(100 * Math.max(0, Math.min(1, fraction)));
  };
  const scan = node => {
    paint(node);
    node.querySelectorAll?.(selector).forEach(paint);
  };
  root._rangePaint = paint;
  root.addEventListener('input', event => paint(event.target), true);
  root.addEventListener('reset', event => queueMicrotask(() => scan(event.target)), true);
  new MutationObserver(records => {
    for (const row of records) {
      if (row.type === 'attributes') paint(row.target);
      else row.addedNodes.forEach(scan);
    }
  }).observe(root, {subtree:true, childList:true, attributes:true, attributeFilter:['value','min','max','step','data-exact-slider-fill']});
  scan(root);
}
