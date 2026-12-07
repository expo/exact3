type Reply = { ok: boolean; message: string };

function App() {
  const name = state("");
  const email = state("");
  const tried = state(false);
  const reply = mutation<Reply>();
  const nameOk = name.trim() !== "";
  const emailOk = email.includes("@");
  const done = reply?.ok ?? false;
  const refusal = match(reply, { some: (r) => (r.ok ? "" : r.message), none: () => "" });

  function setName(value: string) {
    name = value;
  }
  function setEmail(value: string) {
    email = value;
  }
  function submit() {
    tried = true;
    if (nameOk && emailOk) {
      send(reply, register(name.trim(), email));
    }
  }

  return (
    <column gap={8} padding={16}>
      {done ? (
        <text testId="status">Welcome, {name.trim()}!</text>
      ) : (
        <>
          <input value={name} onInput={setName} aria-label="Name" testId="name" />
          {tried && !nameOk && <text testId="name-error">Enter your name.</text>}
          <input value={email} onInput={setEmail} aria-label="Email" testId="email" />
          {tried && !emailOk && <text testId="email-error">Enter an email with @.</text>}
          <button onPress={submit} testId="submit">Create account</button>
          {refusal !== "" && <text role="status" testId="status">{refusal}</text>}
        </>
      )}
    </column>
  );
}
