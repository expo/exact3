import {expect, test} from 'bun:test';
import {
  bodyRowRev,
  compileSlabLayout,
  identityKeyHash,
  materializeViewportSlab,
  openViewportSlab,
  projectSnapshotToSlab,
  viewSlabFrame,
} from '../view-slab.mjs';

const itemLayout = compileSlabLayout({
  id: 'n',
  title: 's',
  done: 'b',
  note: ['?', 's'],
});

function encodeBody(rev, payloadObj) {
  const json = new TextEncoder().encode(JSON.stringify(payloadObj));
  const out = new Uint8Array(12 + json.length);
  const dv = new DataView(out.buffer);
  dv.setBigUint64(0, BigInt(rev), false);
  dv.setUint32(8, json.length, false);
  out.set(json, 12);
  return out;
}

function decodeBody(body) {
  const dv = new DataView(body.buffer, body.byteOffset, body.byteLength);
  const len = dv.getUint32(8, false);
  return JSON.parse(new TextDecoder().decode(body.subarray(12, 12 + len)));
}

function encodeReceipt({grant = 7n, lease = 1n, generation = 1n, base = 0n, next = 1n, head = 1n, rows}) {
  const parts = [];
  const header = new Uint8Array(54);
  const hdv = new DataView(header.buffer);
  hdv.setUint16(0, 0x0108, false);
  hdv.setBigUint64(2, grant, false);
  hdv.setBigUint64(10, lease, false);
  hdv.setBigUint64(18, generation, false);
  hdv.setBigUint64(26, base, false);
  hdv.setBigUint64(34, next, false);
  hdv.setBigUint64(42, head, false);
  parts.push(header);

  const pushU32 = v => {
    const b = new Uint8Array(4);
    new DataView(b.buffer).setUint32(0, v, false);
    parts.push(b);
  };
  const pushU8 = v => parts.push(new Uint8Array([v]));
  const pushEmptyKey = () => pushU32(0);

  // collection key (empty), anchor (None = 0), low edge (0, 0), high edge (0, 0), changes (0 = full), row count
  pushEmptyKey();
  pushU8(0);
  pushU8(0); pushU8(0);
  pushU8(0); pushU8(0);
  pushU8(0);
  pushU32(rows.length);

  for (const row of rows) {
    // identity = u32 collectionId + key([tag=6 bytes])
    pushU32(1);
    pushU32(1);
    pushU8(6);
    const idBytes = new TextEncoder().encode(row.key);
    pushU32(idBytes.length);
    parts.push(idBytes);
    // position = 2 empty keys
    pushEmptyKey();
    pushEmptyKey();
    // body = u64 rev + u32 len + payload
    parts.push(encodeBody(row.rev, row.payload));
  }

  const total = parts.reduce((sum, p) => sum + p.length, 0);
  const out = new Uint8Array(total);
  let off = 0;
  for (const p of parts) {
    out.set(p, off);
    off += p.length;
  }
  return out;
}

test('viewSlabFrame projects binary receipts into Transferable IBSL v1 slabs with O(changed) skip', async () => {
  const firstReceipt = encodeReceipt({
    next: 1n,
    rows: [
      {key: 'row-1', rev: 10n, payload: {id: 1, title: 'Alpha', done: false, note: 'café 🚀'}},
      {key: 'row-2', rev: 20n, payload: {id: 2, title: 'Beta 😀', done: true, note: null}},
    ],
  });
  const secondReceipt = encodeReceipt({
    base: 1n,
    next: 2n,
    rows: [
      {key: 'row-1', rev: 10n, payload: {id: 1, title: 'Alpha', done: false, note: 'café 🚀'}},
      {key: 'row-2', rev: 21n, payload: {id: 2, title: 'Beta updated', done: false, note: 'ok'}},
    ],
  });

  const source = {
    view(_receive, _clear) {
      return {
        key: 7n,
        async call(op) {
          if (op === 'open') return {ok: true, value: firstReceipt};
          if (op === 'return_credit') return {ok: true, value: secondReceipt};
          if (op === 'close') return {ok: true, value: null};
          throw Error(`unexpected op ${op}`);
        },
      };
    },
  };

  const vf = viewSlabFrame(source, itemLayout, src => decodeBody(src.body));
  await vf.open(new Uint8Array());

  const firstMat = vf.materialize();
  expect(firstMat.reused).toBe(0);
  expect(firstMat.decoded).toBe(2);
  expect(firstMat.rows).toEqual([
    {id: 1, title: 'Alpha', done: false, note: 'café 🚀'},
    {id: 2, title: 'Beta 😀', done: true, note: null},
  ]);

  const slabBuf = vf.currentBuffer();
  const {port1, port2} = new MessageChannel();
  const transferred = await new Promise(resolve => {
    port1.onmessage = ({data}) => resolve(data);
    const copy = slabBuf.slice(0);
    port2.postMessage(copy, [copy]);
  });
  port1.close();
  port2.close();

  const transferredView = openViewportSlab(transferred, itemLayout);
  expect(transferredView.slabId).toBe(1n);
  expect(transferredView.rowCount).toBe(2);
  expect(transferredView.rowMeta(0).rowRev).toBe(10n);
  expect(transferredView.rowMeta(1).rowRev).toBe(20n);
  expect(transferredView.getString(0, 3)).toBe('café 🚀');
  expect(transferredView.getString(1, 3)).toBeNull();

  await vf.returnCredit(1n);
  const secondMat = vf.materialize();
  expect(secondMat.reused).toBe(1);
  expect(secondMat.decoded).toBe(1);
  expect(secondMat.rows[0]).toBe(firstMat.rows[0]);
  expect(secondMat.rows[1]).toEqual({id: 2, title: 'Beta updated', done: false, note: 'ok'});

  await vf.close();
});

test('projectSnapshotToSlab + bodyRowRev + identityKeyHash match Rust FNV-1a directory semantics', () => {
  const idA = new TextEncoder().encode('item:a');
  const bodyA = encodeBody(99n, {id: 7, title: 'Seven', done: true, note: null});
  expect(bodyRowRev(bodyA)).toBe(99n);
  const buf = projectSnapshotToSlab(
    {next: 5n, rows: [{identity: idA, body: bodyA}]},
    itemLayout,
    src => decodeBody(src.body),
  );
  const view = openViewportSlab(buf, itemLayout);
  expect(view.slabId).toBe(5n);
  expect(view.rowMeta(0)).toEqual({
    keyHash: identityKeyHash(idA),
    rowRev: 99n,
    flags: 0,
  });
  const first = materializeViewportSlab(view);
  const second = materializeViewportSlab(view, first.cache);
  expect(second.reused).toBe(1);
  expect(second.decoded).toBe(0);
  expect(second.rows[0]).toBe(first.rows[0]);
});
