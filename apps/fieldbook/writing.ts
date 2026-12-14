export function writingStats(text: string): { words: number; minutes: number; characters: number } {
  const prose = text.replace(/!\[([^\[\]\r\n]*)\]\(data:image\/(png|jpeg);base64,[A-Za-z0-9+/]+=*\)/g, "$1");
  const words = prose.match(/\S+/g)?.length ?? 0;
  return { words, minutes: Math.ceil(words / 200), characters: prose.length };
}
