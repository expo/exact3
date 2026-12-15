class ItemEntry {
  constructor({element, props, events}) {
    this.input = document.createElement('input');
    this.input.type = 'text';
    this.input.autocapitalize = 'characters';
    this.input.enterKeyHint = 'search';
    this.input.style.cssText = 'box-sizing:border-box;width:100%;height:100%;border:1px solid #bbb4aa;border-radius:12px;padding:0 16px;font:inherit;color:inherit;background:transparent';
    this.input.onkeydown = event => {
      if (event.key === 'Enter' && !event.isComposing && this.input.value.trim()) {
        event.preventDefault();
        events.emit('entered', this.input.value);
      }
    };
    this.setProps(props);
    element.append(this.input);
  }
  setProps({prompt}) {
    this.input.placeholder = prompt;
    this.input.setAttribute('aria-label', prompt);
  }
  destroy() {
    this.input.remove();
  }
}

export const roster = {'item-entry': {view: ItemEntry}};
