# Forms: an account form that checks its fields

Build a form that creates an account.

- A text field `name`, labelled `Name` for assistive technology, and a text
  field `email`, labelled `Email`.
- A button `submit` with the text `Create account`.
- Pressing `submit` checks both fields. A name is valid when it is not blank
  once trimmed; an email is valid when it contains `@`. Until `submit` is
  first pressed, no error shows. From then on, an invalid name shows
  `name-error` with `Enter your name.` and an invalid email shows
  `email-error` with `Enter an email with @.`; each error goes as soon as
  its field becomes valid.
- When both are valid, pressing `submit` sends the server one request,
  `register(name, email)`, with the name trimmed. It answers this record:
  `ok` (a boolean) and `message` (a string).
- If `ok` is true, `status` shows `Welcome, <name>!` and the form is gone.
  If it is false, `status` shows the server's `message` and the form stays,
  so the person can correct it and press `submit` again.
- Nothing is sent while a field is invalid.
