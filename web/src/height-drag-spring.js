const heightSpringAnimations = new WeakMap();

function stopHeightSpring(target) {
  heightSpringAnimations.get(target)?.();
}

function heightSpring(target, from, velocity, config) {
  const to = heightShown(target);
  if (!Number.isFinite(to) || !Number.isFinite(from)) {
    target.removeAttribute('data-exact-hold-height');
    return;
  }
  const [stiffness, damping, mass, delay] = config;
  const x = from - to;
  const alpha = damping / (2 * mass), omegaSquared = stiffness / mass;
  const d = alpha * alpha - omegaSquared, epsilon = omegaSquared * 1e-12;
  const initial = velocity + alpha * x;
  let sample;
  if (d < -epsilon) {
    const omega = Math.sqrt(-d), b = initial / omega;
    sample = t => {
      const decay = Math.exp(-alpha * t), phase = omega * t;
      const c = Math.cos(phase), s = Math.sin(phase);
      return [decay * (x * c + b * s),
        decay * ((-alpha * x + b * omega) * c + (-alpha * b - x * omega) * s)];
    };
  } else if (Math.abs(d) <= epsilon) {
    sample = t => {
      const decay = Math.exp(-alpha * t), value = x + initial * t;
      return [decay * value, decay * (initial - alpha * value)];
    };
  } else {
    const root = Math.sqrt(d);
    const r1 = -omegaSquared / (alpha + root), r2 = -alpha - root;
    const moving = velocity - r1 * x;
    sample = t => {
      const e1 = Math.exp(r1 * t), e2 = Math.exp(r2 * t);
      const phi = -e1 * Math.expm1((r2 - r1) * t) / (r1 - r2);
      return [x * e1 + moving * phi, r1 * x * e1 + moving * (r1 * phi + e2)];
    };
  }
  const frames = [];
  for (let step = 0; step < heightSpringLimit; step++) {
    const [offset, speed] = sample(step / heightSpringRate);
    if (Math.abs(offset) < heightSpringRest && Math.abs(speed) < heightSpringRest) break;
    frames.push({height: Math.max(0, to + offset) + 'px'});
  }
  if (!frames.length) {
    target.removeAttribute('data-exact-hold-height');
    return;
  }
  const duration = frames.length * 1000 / heightSpringRate;
  frames.push({height: to + 'px'});
  const animation = target.animate(frames, {duration, delay: delay * 1000, fill: 'backwards'});
  const bound = target.style.height;
  const observer = new MutationObserver(() => {
    const next = heightSpringConfig(target);
    if (target.style.height === bound && next === config) return;
    const start = heightShown(target);
    stop();
    if (next) heightSpring(target, start, 0, next);
    else heightTransitionFrom(target, start, target.style.height);
  });
  function stop() {
    observer.disconnect();
    heightSpringAnimations.delete(target);
    animation.cancel();
  }
  observer.observe(target, {attributes: true, attributeFilter: ['style', 'class']});
  heightSpringAnimations.set(target, stop);
  animation.finished.then(() => {
    if (heightSpringAnimations.get(target) !== stop) return;
    observer.disconnect();
    heightSpringAnimations.delete(target);
    target.removeAttribute('data-exact-hold-height');
  }, () => {});
}
