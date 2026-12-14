let i=["ArrowUp","ArrowLeft","ArrowDown","ArrowRight"].indexOf(e.key);
if(i<0||e.defaultPrevented||e.exactTabs||e.shiftKey||e.altKey||e.metaKey||e.ctrlKey||e.isComposing||e.keyCode==229)return;
let n=e.target,p=n.closest?.("[role=tablist]");
if(!p||!(i%2)!=(p.ariaOrientation=="vertical")||n!=document.activeElement||n.isContentEditable)return;
