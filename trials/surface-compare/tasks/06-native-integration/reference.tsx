function App() {
  const copied = state(false);
  const presses = state(0);
  const link = "https://example.com/invite/42";
  const reset = task(after(2000, hide), { when: copied, key: presses });

  function copy() {
    copyText(link);
    haptic("success");
    copied = true;
    presses = presses + 1;
  }
  function hide() {
    copied = false;
  }
  function visit() {
    openURL(link);
  }

  return (
    <column gap={8} padding={16}>
      <text testId="link">{link}</text>
      <button onPress={copy} aria-label="Copy invite link" testId="copy">Copy link</button>
      <button onPress={visit} testId="open">Open in browser</button>
      {copied && <text role="status" testId="copied">Copied</text>}
    </column>
  );
}
