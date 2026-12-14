function setRootFontSize(value) {
  let css;
  if (typeof value === 'number' && Number.isFinite(value) && value > 0) {
    css = value + 'px';
  } else if (value === 'medium') {
    css = 'medium';
  } else if (typeof value === 'string' && value.endsWith('%') &&
      /^[+\-]?(?:\d+|\d*\.\d+)(?:[eE][+\-]?\d+)?%$/.test(value)) {
    const ratio = Number(value.slice(0, -1)) / 100;
    if (Number.isFinite(ratio) && ratio > 0) css = value;
  }
  if (css === undefined) {
    console.error('setRootFontSize expects positive pixels, a positive percentage, or medium');
    return;
  }
  document.documentElement.style.fontSize = css;
}
