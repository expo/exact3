import { once } from './differential.mjs';
export const capturePorts = new Map([
  ['-capture-fraction', ['element']],
  ['-capture-entries', ['element']],
  ['-capture-shared', ['element']],
  ['-capture-keys', ['element']],
  ['-capture-width', ['element']],
  ['-capture-header', ['element', 'document']],
  ['-capture-both', ['document']],
  ['-capture-interleaved', ['element']],
]);

export function captureSource(source, selection) {
  if (!capturePorts.has(selection)) return source;
  source = once(source, 'state count = 0', 'state count = 60');
  source = once(source, 'estimated-item-height=96', 'estimated-item-height=64');
  source = once(source, 'row height=96 gap=8', 'row height=(position == -1 ? 72 : 128) gap=8');
  source = once(source, 'height=96 flex=1', 'height="100%" flex=1');
  const detail = '        text "Details" testId="detail"';
  const rows = 'range(count + prepended)';
  if (selection === '-capture-fraction') {
    source = once(source, 'prepended = prepended + 12', 'prepended = prepended + 1');
    source = once(source, 'estimated-item-height=64', 'estimated-item-height=40.5');
    source = once(source, '(position == -1 ? 72 : 128)', '(position == -99 ? 40 : 40.5)');
  }
  if (selection === '-capture-entries' || selection === '-capture-shared') {
    source = once(source, '  action fill', '  state reversed = false\n  action reverse:\n    reversed = !reversed\n  action fill');
    source = once(source, '          row height=40:', [
      '          row height=40:',
      '            link href="#later" testId="later":',
      '              text "Later"',
      '            button press=reverse testId="reverse":',
      '              text "Reverse"',
    ].join('\n'));
    source = once(source, '            for position in ' + rows + ' key=position - prepended:',
      '            for position in range(count).map(i => reversed ? count - i - 1 : i) key=position:');
    if (selection === '-capture-shared') {
      source = once(source, '  detail "/detail"', '  detail "/detail"\n  again "/again"');
      source = once(source, '      else:\n        column:', '      if top(nav).name != "detail":\n        column:');
      source = once(source, '          row height=40:', '          row height=40:\n            link href="/again" testId="again":\n              text "Again"');
    }
  }
  if (selection === '-capture-width') {
    source = once(source, 'component App:\n', [
      'type Metrics = { width: number }', 'component App:',
      '  resource metrics = exactViewport() as shape Metrics', '',
    ].join('\n'));
    source = once(source, '(position == -1 ? 72 : 128)', '(metrics.width < 400 ? 72 : 128)');
  }
  if (selection === '-capture-keys') {
    source = once(source, '  action fill', [
      '  state generation = 0', '  state visible = 60',
      '  action rotate:', '    generation = generation + 1',
      '  action emptyRows:', '    visible = 0',
      '  action fewRows:', '    visible = 6',
      '  action allRows:', '    visible = 60',
      '  action fill',
    ].join('\n'));
    source = once(source, rows + ' key=position - prepended:', 'range(visible) key=generation * 60 + position:');
    return once(source, detail, [
      '        column:', '          text "Details" testId="detail"',
      '          button press=rotate testId="change":', '            text "Change keys"',
      '          button press=emptyRows testId="empty":', '            text "Empty rows"',
    ].join('\n')).replace('          row height=40:', [
      '          row height=40:',
      '            button press=fewRows testId="few":', '              text "First rows"',
      '            button press=allRows testId="all":', '              text "All rows"',
    ].join('\n'));
  }
  if (selection === '-capture-interleaved') {
    source = once(source, '  action fill', [
      '  state dropped = false', '  action drop:',
      '    dropped = true', '    count = 60', '  action fill',
    ].join('\n'));
    source = once(source, rows, 'range(count).filter(i => !dropped || i >= 2)');
    source = once(source, '          row height=40:', [
      '          row height=40:', '            button press=drop testId="drop":',
      '              text "Drop rows"',
    ].join('\n'));
    return once(source, detail, [
      '        column:', '          text "Details" testId="detail"',
      '          button press=fill(12) testId="shrink":', '            text "Short list"',
    ].join('\n'));
  }
  if (selection === '-capture-header') {
    source = once(source, '  action fill', '  state short = false\n  action shorten:\n    short = true\n  action fill');
    source = once(source, 'prepended = prepended + 12', 'prepended = prepended + 2');
    source = once(source, '/*control.window-children*/', '/*control.element-reached*/');
    source = once(source, '          row height=40:', '          if !short:\n            view height=40\n          row height=40:');
  }
  if (selection === '-capture-both') {
    const listStart = '          list virtualized=';
    const first = once(source, listStart, listStart).indexOf(listStart);
    const list = source.slice(first).trimEnd();
    const second = list.replace('max-height="none"', 'height=240 overflow-y="auto"')
      .replace('testId="list"', 'testId="inner"').replaceAll('row-${', 'inner-row-${')
      .replaceAll('detail-${', 'inner-detail-${').replace(rows, 'range(count)')
      .replaceAll('position - prepended', 'position');
    return once(source.slice(0, first), detail, [
      '        column:', '          text "Details" testId="detail"',
      '          button press=prepend testId="change":', '            text "Prepend"',
    ].join('\n')).replace('          row height=40:', '          row height=0:') + list + '\n' + second + '\n';
  }
  if (selection === '-capture-entries' || selection === '-capture-shared') {
    return once(source, detail, '        column:\n          text "Details" testId="detail"\n          button press=reverse testId="reverse-away":\n            text "Reverse"');
  }
  return once(source, detail, [
    '        column:', '          text "Details" testId="detail"',
    '          button press=prepend testId="change":', '            text "Prepend"',
    ...(selection === '-capture-header'
      ? ['          button press=shorten testId="shorten":', '            text "Shorten"'] : []),
  ].join('\n'));
}
