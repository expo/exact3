import type { TypeScriptSources } from "./app.contract";

const senders = ["Operations", "Travel", "Research", "Logistics", "Facilities"];
const subjects = ["Visit schedule", "Invoice", "Field report", "Agenda", "Team update"];

// Produce the same bounded page as the native store for either mailbox.
export const mailWindow: TypeScriptSources["mailWindow"] = (split, offset) => {
  if ((split !== 0 && split !== 1) || offset < 0 || offset > 49800 || offset % 1 !== 0) {
    throw new Error("Invalid mailbox window");
  }
  const rows = [];
  const base = split * 50000 + offset;
  for (let id = base; id < base + 200; id++) {
    rows.push({
      id,
      sender: senders.slice(id % senders.length)[0],
      subject: subjects.slice(Math.floor(id / 3) % subjects.length)[0] + " #" + id,
      snippet: "Please review the attached notes from meeting " + id + ".",
      unread: id % 3 === 0,
    });
  }
  return rows;
};
