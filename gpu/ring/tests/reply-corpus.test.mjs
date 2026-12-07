import { expect, test } from 'bun:test';
import { readFile } from 'node:fs/promises';
import { loadReplyCorpus } from '../../web/tests/reply-corpus.mjs';
import { decodeReplies } from '../../web/shared/replies.mjs';

const source = await readFile('gpu/web/tests/reply-cases.hex.txt', 'utf8');
const fetcher = text => async path => ({
  ok: path === './reply-cases.hex.txt',
  text: async () => text,
});

test('the browser loads the complete generated reply corpus', async () => {
  const bytes = await loadReplyCorpus(fetcher(source));
  expect(bytes.length).toBe(2628);
  expect(decodeReplies(bytes).length).toBe(82);
});

test('seed: a reply corpus missing its final byte is refused', async () => {
  const truncated = source.trim().slice(0, -2);
  const bytes = await loadReplyCorpus(fetcher(truncated));
  expect(() => decodeReplies(bytes)).toThrow(/reply checksum|reply truncated/);
});
