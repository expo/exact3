import { marked } from "marked";
export function main(markdown) { return marked.parse(markdown); }
