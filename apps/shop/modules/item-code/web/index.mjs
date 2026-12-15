export async function normalize({value}) {
  return value.trim().replace(/[a-z]/g, letter => letter.toUpperCase());
}
