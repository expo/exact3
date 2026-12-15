export async function copyLabel({ text }) {
  await navigator.clipboard.writeText(text);
  return true;
}
