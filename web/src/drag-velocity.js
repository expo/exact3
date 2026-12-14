function dragSample(samples, time, position) {
  const last = samples.at(-1);
  if (last?.[0] === time) last[1] = position;
  else if (!last || last[0] < time) {
    if (samples.length === 16) samples.shift();
    samples.push([time, position]);
  }
}

function dragVelocity(samples, now) {
  let weights = 0, times = 0, positions = 0;
  for (const [time, position] of samples) {
    const weight = Math.max(0, 1 - (now - time) / 100);
    weights += weight;
    times += weight * (time - now);
    positions += weight * position;
  }
  const meanTime = times / weights, meanPosition = positions / weights;
  let covariance = 0, variance = 0;
  for (const [time, position] of samples) {
    const weight = Math.max(0, 1 - (now - time) / 100);
    const offset = time - now - meanTime;
    covariance += weight * offset * (position - meanPosition);
    variance += weight * offset * offset;
  }
  return variance > 0 ? 1000 * covariance / variance : 0;
}
