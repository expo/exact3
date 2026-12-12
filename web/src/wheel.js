function wheelPayload(e) {
  // Read the unit first. Some browsers convert line deltas when they are read before deltaMode.
  const mode = e.deltaMode, node = e.currentTarget, box = node.getBoundingClientRect();
  return [e.clientX - box.left - node.clientLeft, e.clientY - box.top - node.clientTop,
    e.deltaX, e.deltaY, mode, e.shiftKey, e.ctrlKey, e.altKey, e.metaKey];
}
