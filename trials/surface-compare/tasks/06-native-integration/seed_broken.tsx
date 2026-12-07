function App() {
  const copied = state(false);
  const link = "https://example.com/invite/42";

  function copy() {
    copyText(link);
    haptic("success");
    copied = true;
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
