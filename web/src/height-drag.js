let heightContact;

function heightShown(target) {
  return Number.parseFloat(getComputedStyle(target).height);
}

function heightAttached(node) {
  return node.isConnected && !node.closest('[inert],[disabled],[hidden]') && !node.matches(':disabled');
}

function heightVisible(node, style) {
  return style.visibility === 'visible' && node.getClientRects().length !== 0;
}

function heightSample(samples, time, shown) {
  const last = samples.at(-1);
  if (last?.[0] === time) last[1] = shown;
  else if (!last || last[0] < time) {
    if (samples.length === 16) samples.shift();
    samples.push([time, shown]);
  }
}

function heightVelocity(samples, now) {
  let weights = 0, times = 0, heights = 0;
  for (const [time, height] of samples) {
    const weight = Math.max(0, 1 - (now - time) / 100);
    weights += weight;
    times += weight * (time - now);
    heights += weight * height;
  }
  const meanTime = times / weights, meanHeight = heights / weights;
  let covariance = 0, variance = 0;
  for (const [time, height] of samples) {
    const weight = Math.max(0, 1 - (now - time) / 100);
    const offset = time - now - meanTime;
    covariance += weight * offset * (height - meanHeight);
    variance += weight * offset * offset;
  }
  return variance > 0 ? 1000 * covariance / variance : 0;
}

function attachHeightDrag(handle, deliver) {
  handle.dataset.exactHeightHandle = '';
  let suppressClick;
  handle.addEventListener('click', event => {
    if (suppressClick !== undefined && event.isTrusted && event.detail > 0 &&
        (event.pointerId === undefined || event.pointerId === suppressClick)) {
      suppressClick = undefined;
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  }, true);
  handle.addEventListener('pointerdown', event => {
    if (event.isTrusted && event.isPrimary) suppressClick = undefined;
    if (heightContact || !event.isTrusted || !event.isPrimary || event.button !== 0 ||
        event.target.closest('button,a,input,textarea,select,[contenteditable]')) return;
    const target = handle.parentElement?.closest('[data-exact-height-target]');
    if (!target || !r.contains(target)) return;
    function eligibleHeight() {
      if (!heightAttached(handle) || !heightAttached(target)) return NaN;
      const style = getComputedStyle(target);
      return style.boxSizing === 'border-box' && heightVisible(target, style) &&
        heightVisible(handle, getComputedStyle(handle)) ? Number.parseFloat(style.height) : NaN;
    }
    if (!Number.isFinite(eligibleHeight())) return;
    const pointer = event.pointerId;
    const listeners = new AbortController();
    const options = {signal: listeners.signal};
    const samples = [];
    const {clientX: startX, clientY: startY} = event;
    let origin, base, held, shown, authored = target.style.height;
    const live = () => r.isConnected && r.contains(handle) && target.contains(handle);
    const requested = y => Math.max(0, Math.min(3.4028234663852886e38, base - (y - origin)));

    function close() {
      if (heightContact !== close) return false;
      heightContact = undefined;
      if (origin !== undefined) suppressClick = pointer;
      listeners.abort();
      observer.disconnect();
      if (handle.hasPointerCapture(pointer)) handle.releasePointerCapture(pointer);
      return true;
    }
    function settle(from, velocity) {
      if (target.style.getPropertyPriority('height') !== 'important') authored = target.style.height;
      if (!r.contains(target)) {
        target.style.height = authored;
        target.removeAttribute('data-exact-hold-height');
      } else if (typeof heightSpring === 'function') {
        target.style.height = authored;
        heightSpring(target, from, velocity);
      } else {
        // Start from the displayed box, including the browser's size constraints.
        target.style.setProperty('height', from + 'px', 'important');
        heightShown(target);
        target.removeAttribute('data-exact-hold-height');
        target.style.height = authored;
      }
    }
    function cancel() {
      if (close() && origin !== undefined) settle(heightShown(target), 0);
    }
    function follow(move) {
      const value = requested(move.clientY);
      if (target.style.getPropertyPriority('height') !== 'important') authored = target.style.height;
      target.style.setProperty('height', value + 'px', 'important');
      held = value;
    }
    function sample(event) {
      shown = eligibleHeight();
      if (!Number.isFinite(shown)) return false;
      heightSample(samples, event.timeStamp, shown);
      return true;
    }
    function move(next) {
      if (next.pointerId !== pointer) return;
      if (!live() || (next.pointerType === 'mouse' && next.buttons === 0)) return cancel();
      if (origin === undefined) {
        const dx = Math.abs(next.clientX - startX), dy = Math.abs(next.clientY - startY);
        if (dx > 4 && dx >= dy) return cancel();
        if (dy <= 4 || dy <= dx) return;
        if (!sample(next)) return cancel();
        base = shown;
        origin = next.clientY;
        target.setAttribute('data-exact-hold-height', '');
        if (typeof stopHeightSpring === 'function') stopHeightSpring(target);
      }
      follow(next);
      if (!sample(next)) return cancel();
      next.preventDefault();
      next.stopPropagation();
    }
    function finish(end) {
      if (end.pointerId !== pointer) return;
      if (end.type !== 'pointerup' || origin === undefined || !live()) return cancel();
      if (requested(end.clientY) !== held) follow(end);
      if (!sample(end)) return cancel();
      const velocity = heightVelocity(samples, end.timeStamp);
      if (!close()) return;
      try {
        deliver({height: shown, velocity, stopPropagation() {}});
      } finally {
        settle(shown, velocity);
      }
    }
    const observer = new MutationObserver(records => {
      const ordinary = target.style.getPropertyPriority('height') !== 'important';
      if (!ordinary && records.every(record => record.target === target && record.attributeName === 'style')) return;
      if (!live() || !Number.isFinite(eligibleHeight())) return cancel();
      if (held !== undefined && ordinary) {
        authored = target.style.height;
        target.style.setProperty('height', held + 'px', 'important');
      }
    });
    handle.setPointerCapture(pointer);
    heightContact = close;
    handle.addEventListener('pointermove', move, options);
    for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) {
      handle.addEventListener(type, finish, options);
    }
    for (let node = handle; node; node = node.parentElement) {
      observer.observe(node, {
        childList: true,
        attributes: true,
        attributeFilter: ['class', 'inert', 'disabled', 'hidden', 'style'],
      });
    }
    event.preventDefault();
  });
}
