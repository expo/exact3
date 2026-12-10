// A document draws one placement of a text reader and one group of neighbouring controls.
// Each reader only stores its argument, so a document is admitted to ordered early input
// unless its press clears the draft or reveals the field.
// The transition rows vary the lifetime of a control that was available at the gesture.
const fields = ['none', 'enabled', 'conditional', 'disabled', 'dialog', 'submit'];
const neighbours = ['none', 'press', 'check', 'choice', 'popover', 'modal', 'command-action', 'clear'];
export function* shapes() {
  for (const field of fields) for (const next of neighbours) yield {field, next, transition:'keep'};
  for (const transition of ['remove','disable'])
    yield {field:'enabled', next:'press', transition};
}

export function shapeActs({field, next, transition}) {
  if (transition !== 'keep') return ['type','press'];
  const acts = ['load'];
  if (['enabled','submit'].includes(field)) acts.push('type','compose','cold-value');
  if (field === 'submit') acts.push('enter');
  if (['dialog','disabled'].includes(field)) acts.push('back');
  if (next !== 'none') acts.push('press');
  if (next === 'press' && field !== 'enabled' && field !== 'submit') acts.push('policy');
  if (next === 'check' || next === 'choice') acts.push('toggle');
  if (['popover','modal','command-action'].includes(next)) acts.push('invoke');
  if (next === 'modal') acts.push('escape');
  if (next === 'clear' && ['enabled','submit'].includes(field)) acts.push('type-clear');
  return acts;
}

export const shapeName = ({field,next,transition}) => [field,next,transition].join('-');

export function contract({field,next,transition}, publication) {
  const lines = [];
  const add = (s,indent=0) => lines.push(' '.repeat(6+indent)+s);
  const control = line => {
    if (transition === 'remove') add('if !started:');
    add(line+(transition === 'disable' ? ' disabled=started' : ''), transition === 'remove' ? 2 : 0);
  };
  if (field === 'none' && ['press','modal','popover','command-action','clear'].includes(next)) {
    // The authored conditional gives these button-only pages a fallible boot turn.
    add('if editing:');
    add('text "Editing"',2);
  }
  if (field !== 'none') {
    const input = 'input value=draft input=edit aria-label="Draft" testId="field"';
    if (field === 'dialog' || field === 'conditional') {
      add(field === 'dialog' ? 'dialog id="editor" aria-label="Editor":' : 'if editing:');
      add(input,2);
    } else control(input+({disabled:' disabled=true', submit:' submit=send'}[field] ?? ''));
  }
  if (next !== 'none') control('button "Press" press=press testId="press"'+(next === 'clear' ? ' retainFocus=true' : ''));
  if (next === 'check') add('input type="checkbox" checked=checked change=check aria-label="Check" testId="discrete"');
  if (next === 'choice') {
    add('select value=choice change=choose aria-label="Choice" testId="discrete":');
    add('option "First" value="a"',2);
    add('option "Second" value="b"',2);
  }
  if (next === 'popover' || next === 'command-action') {
    add('button "Menu" popovertarget="menu" testId="invoker"'+(next === 'command-action' ? ' press=press' : ''));
    add('column id="menu" popover="auto" background-color="white":');
    add('text "Menu"',2);
  }
  if (next === 'modal') {
    add('button "Open" commandfor="box" command="show-modal" testId="invoker"');
    add('dialog id="box" aria-label="Box":');
    add('text "Contents"',2);
  }
  const platform = ['none','conditional'].includes(field) && next === 'none';
  return `routes nav:
  tab start "/" render=${publication === 'request' ? 'request' : 'build'}
  tab away "/away" render=request
  notfound render=request
${platform ? 'type Window = { width: number }\n' : ''}
component App:
  state started = false
  state editing = false
  state draft = "a"
  state checked = false
  state choice = "a"
  state presses = 0
  state submitted = ""
  state submits = 0
${platform ? '  resource viewport = exactViewport() as shape Window\n' : ''}  action edit(value: string):
    draft = value
  action press:
    editing = true
    presses = presses + 1
${next === 'clear' ? '    draft = ""\n' : ''}  action check(value: bool):
    checked = value
  action choose(value: string):
    choice = value
  action send:
    submits = submits + 1
    submitted = draft
  action follow(url: string):
    nav = go(nav, url)
  view:
    main navigationKey=\`\${top(nav).id}\` navigate=follow:
      link href="/away":
        text "Away"
      text \`\${started}\` testId="started"
      text draft testId="model"
      text \`\${checked}/\${choice}\` testId="choices"
      text \`\${presses}/\${submits}\` testId="counts"
      text submitted testId="submitted"
${platform ? '      text `\${viewport.width}` testId="width"\n' : ''}${lines.join('\n')}
`;
}
