//! The alternative collector (`mark-sweep`): precise, non-moving mark and
//! sweep with exact-size free lists, the mark bits outside the arena. Run
//! when the words allocated since the last collection pass a window (the
//! live words, at least 256 KiB) or the arena would pass the budget.

use crate::asm::Program;
use crate::realm::*;
use crate::value::Value;

/// Free records by size, rebuilt from a walk of the arena.
pub fn free_lists(words: &[Value]) -> Vec<Vec<u32>> {
    let mut free: Vec<Vec<u32>> = vec![vec![]; 64];
    let mut i = 1;
    while i < words.len() {
        let hw = words[i].as_raw();
        let n = h_size(hw);
        if h_kind(hw) == K_FREE && n < 64 {
            free[n].push(i as u32);
        }
        i += n.max(1);
    }
    free
}

#[allow(clippy::too_many_arguments)]
pub fn collect(
    h: &mut Heap,
    shapes: &mut [Shape],
    roots: &mut [Value],
    regs: &mut [Value],
    frames: &mut [Frame],
    caches: &mut [Cache],
    stats: &mut Stats,
    prog: &Program,
    need: usize,
) -> Result<(), Error> {
    let extent = frames
        .iter()
        .map(|f| f.base as usize + prog.funcs[f.fid as usize].nregs as usize)
        .max()
        .unwrap_or(0);
    let words = &mut h.words;
    let mut marks = vec![0u64; words.len() / 64 + 1];
    let mut stack: Vec<u32> = Vec::new();
    let mark = |v: Value, marks: &mut Vec<u64>, stack: &mut Vec<u32>| {
        if let Some(x) = v.as_obj() {
            let (i, b) = (x as usize / 64, 1u64 << (x % 64));
            if marks[i] & b == 0 {
                marks[i] |= b;
                stack.push(x);
            }
        }
    };
    let all = roots
        .iter()
        .chain(shapes.iter().map(|s| &s.proto))
        .chain(regs[..extent].iter())
        .copied()
        .chain(frames.iter().flat_map(|f| [f.clo, f.gen]))
        .chain(caches.iter().flat_map(|c| c.e.iter().map(|e| e.holder)));
    for v in all {
        mark(v, &mut marks, &mut stack);
    }
    while let Some(x) = stack.pop() {
        let x = x as usize;
        let n = h_size(words[x].as_raw());
        for j in x + 1..x + n {
            mark(words[j], &mut marks, &mut stack);
        }
    }
    let mut live = 0;
    let mut i = 1;
    while i < words.len() {
        let n = h_size(words[i].as_raw());
        if marks[i / 64] & 1 << (i % 64) != 0 {
            live += n;
        } else {
            words[i] = hdr(K_FREE, 0, n, 0);
        }
        i += n;
    }
    h.free = free_lists(words);
    stats.gcs += 1;
    stats.copied_words += live as u64;
    h.since = 0;
    h.window = live.max(MIN_WINDOW);
    let fits = h.free.get(need).is_some_and(|l| !l.is_empty()) || h.words.len() + need <= h.limit;
    if !fits {
        return Err(Error::Heap);
    }
    Ok(())
}
