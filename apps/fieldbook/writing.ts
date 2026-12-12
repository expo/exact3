export function writingStats(text: string): { words: number; minutes: number } {
  const words = text.match(/\S+/g)?.length ?? 0;
  return { words, minutes: Math.ceil(words / 200) };
}
