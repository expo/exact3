import {expect, test} from 'bun:test';

export function registerSelectionRegressions({mode, app, column, page, key, activeTestId, read, readLog, press, patch}) {
  for (const tag of ['input', 'textarea']) {
    test(`${mode} ${tag} settles a rewrite when composition ends without compositionend`, async () => {
      const source = app + `  state draft = "ab"
  state events = ""
  action edit(v: string):
    draft = v
    events = events + "edit;"
  action rewrite:
    draft = "XY"
${column}      ${tag} id="entry" value=draft input=edit aria-label="Draft"
      button "Rewrite" testId="rewrite" press=rewrite retainFocus=true
      text draft testId="draft"
` + readLog;

      for (const end of ['blur', 'input']) {
        const missing = end === 'blur'
          ? "if(!document.hidden)finish({type:'compositionend',stopPropagation(){}});"
          : 'if(n.composing&&!e.isComposing)return finish(e);';
        for (const seeded of [false, true]) await page(mode, source, async p => {
          await key(p, 'Tab', 'Tab', 9);
          await key(p, 'Home', 'Home', 36);
          await key(p, 'ArrowRight', 'ArrowRight', 39);
          // Interrupt delivery of the browser's compositionend to the editor.
          await p.evaluate("addEventListener('compositionend', e => e.stopPropagation(), {capture:true, once:true})");
          await p.send('Input.imeSetComposition', {text:'日', selectionStart:1, selectionEnd:1});
          await press(p, '[data-testid=rewrite]');
          expect(await read(p)).toMatchObject({active:'entry', value:'a日b', draft:'XY', events:'edit;'});
          if (end === 'blur') {
            await key(p, 'Tab', 'Tab', 9);
          } else {
            await p.send('Input.insertText', {text:'日'});
            await p.evaluate("document.getElementById('entry').dispatchEvent(new InputEvent('input', {bubbles:true}))");
          }
          expect(await read(p), end).toMatchObject({value:seeded ? 'a日b' : 'XY', draft:'XY', events:'edit;'});
          if (seeded) return;
          await p.evaluate("document.getElementById('entry').dispatchEvent(new CompositionEvent('compositionend', {bubbles:true}))");
          if (end === 'blur') await key(p, 'Tab', 'Tab', 9, 8);
          await key(p, 'End', 'End', 35);
          await key(p, 'z', 'KeyZ', 90);
          expect(await read(p)).toMatchObject({value:'XYz', draft:'XYz', events:'edit;edit;'});
        }, {seed:seeded ? patch(missing, '') : undefined});
      }
    }, 20000);
  }

  test(`${mode} selectText replaces only the calling row's text`, async () => {
    const source = app + `  action activate:
    selectText("entry")
${column}      for item in ["one", "two"] key=item:
        input id="entry" testId=\`field-\${item}\` focus=activate value="time" aria-label="Entry"
`;
    for (const seeded of [false,true]) await page(mode, source, async p => {
      await key(p, 'Tab', 'Tab', 9);
      await key(p, 'Tab', 'Tab', 9);
      expect(await activeTestId(p)).toBe('field-two');
      await key(p, '3', 'Digit3', 51);
      expect(await p.evaluate('Array.from(document.querySelectorAll("input"), n=>n.value)')).toEqual(['time', seeded ? 'time3' : '3']);
    }, {seed:seeded ? patch('node.select?.();', 'node.setSelectionRange(node.value.length,node.value.length);') : undefined});
  });

  test(`${mode} selectText selects once on focus and ignores a removed target`, async () => {
    for (const field of ['type="text"', 'type="number"', 'inputmode="decimal"']) {
      const source = app + `  state events = ""
  action activate:
    selectText("entry")
  action tick:
    events = "tick"
  action remove:
    events = "removed"
    selectText("entry")
${column}      if events != "removed":
        input id="entry" focus=activate ${field} value="1.25" aria-label="Time"
      button "Tick" press=tick retainFocus=true testId="tick"
      button "Remove" press=remove testId="remove"
` + readLog;
      await page(mode, source, async p => {
        await key(p, 'Tab', 'Tab', 9);
        await key(p, '3', 'Digit3', 51);
        expect(await read(p)).toMatchObject({active:'entry', value:'3'});
        await press(p, '#entry');
        await press(p, '[data-testid=tick]');
        await key(p, '4', 'Digit4', 52);
        expect(await read(p)).toMatchObject({active:'entry', value:'34', events:'tick'});
        await press(p, '[data-testid=remove]');
        expect((await read(p)).tag).toBeNull();
      });
    }
  }, 20000);
}
