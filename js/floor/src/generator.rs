//! Generators. A suspended generator is a record holding its registers; a
//! running one is a frame above a caller record that names the generator,
//! as a constructor's frame stands above the record of its instance.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

pub const GEN_STATE: usize = 2;
pub const GEN_CLOSURE: usize = 3;
pub const GEN_RESUME: usize = 4;
pub const GEN_SAVED: usize = 5;
pub const GEN_DST: usize = 6;
pub const GEN_ARGC: usize = 7;
const WAITING: i32 = 0;
const RUNNING: i32 = 1;
const DONE: i32 = 2;
/// Made and not yet resumed: `return` and `throw` complete it without
/// running its body.
pub const FRESH: i32 = 3;

/// `{ value, done }`, in room the caller has made.
pub unsafe fn result(vm: &mut Vm, value: V, done: bool) -> V {
    if vm.result_shape == u32::MAX {
        let root = vm.root_shape(vm.object_proto, K_OBJ, 2);
        let with_value = vm.transition(root, vm.value_atom, 0);
        vm.result_shape = vm.transition(with_value, vm.done_atom, 0);
    }
    let shape = vm.result_shape;
    let p = vm.alloc(4);
    *p = header(shape, K_OBJ, 0, 2);
    *p.add(1) = UNDEF;
    *p.add(2) = value;
    *p.add(3) = boolean(done);
    obj(p)
}
unsafe fn after(vm: &mut Vm, ret: *mut u64) {
    vm.block_charge((*ret.sub(1) >> 32) as u32);
}

/// Under liveness maps a register the maps call dead may hold a record a
/// collection moved without it: a suspended generator keeps none of them.
unsafe fn drop_dead(vm: &Vm, body: &Body, ret: *mut u64, saved: V) {
    if vm.gc_mode != 2 {
        return;
    }
    let i = body.inst_of[ret.sub(1).offset_from(body.code) as usize] as usize;
    let w = body.live_words;
    for r in 0..body.nregs as usize {
        if body.after[i * w + r / 64] >> (r % 64) & 1 == 0 {
            *ptr(saved).add(2 + r) = UNDEF;
        }
    }
}

/// The helper a generator function calls first: its frame becomes a
/// generator, which is the call's answer.
/// Where a resumption delivers: the register taking the sent value, and
/// the one taking the resumption's kind at a suspension point.
fn delivery(at: isize, mode: Option<usize>) -> V {
    int(at as i32 & 0xffff | (mode.map_or(0, |m| m as i32 + 1) << 16))
}

pub unsafe fn start(vm: &mut Vm, dst: *mut V, mode: Option<usize>, ret: *mut u64) -> Run<*mut u64> {
    let body = &*(*ptr((*vm.fp).closure).add(FUN_BODY) as *const Body);
    let kept = if body.keep_args {
        (*vm.fp).argc as usize
    } else {
        0
    };
    let n = body.nregs as usize + kept;
    let at = dst.offset_from(vm.regs);
    vm.make_room(32 + n)?;
    let f = *vm.fp;
    let proto = vm.get(f.closure, vm.prototype_atom)?;
    let proto = if is_obj(proto) {
        proto
    } else {
        vm.generator_proto
    };
    let shape = vm.root_shape(proto, K_GEN, 0);
    let saved = vm.new_slots(n);
    std::ptr::copy_nonoverlapping(vm.regs, ptr(saved).add(2), n);
    drop_dead(vm, body, ret, saved);
    let p = vm.alloc(8);
    *p = header(shape, K_GEN, 0, 0);
    *p.add(1) = UNDEF;
    *p.add(GEN_STATE) = int(FRESH);
    *p.add(GEN_CLOSURE) = (*vm.fp).closure;
    *p.add(GEN_RESUME) = int(ret.offset_from(vm.code.as_ptr()) as i32);
    *p.add(GEN_SAVED) = saved;
    *p.add(GEN_DST) = delivery(at, mode);
    *p.add(GEN_ARGC) = int(f.argc as i32);
    *f.dst = obj(p);
    vm.regs = f.regs;
    vm.fp = vm.fp.sub(1);
    after(vm, f.ret_pc);
    Ok(f.ret_pc)
}

/// `yield`: the frame's registers go back to the generator's record and
/// the resumer takes `{ value, done: false }`.
pub unsafe fn suspend(
    vm: &mut Vm,
    dst: *mut V,
    mode: Option<usize>,
    args: *mut V,
    argc: usize,
    ret: *mut u64,
) -> Run<*mut u64> {
    if (*vm.fp).ret_pc != vm.gen_fix {
        return Err(vm.type_error("a yield outside a generator's frame"));
    }
    let at = dst.offset_from(vm.regs);
    vm.make_room(8)?;
    let value = if argc > 0 { *args } else { UNDEF };
    let r = *vm.fp.sub(1);
    let p = ptr(r.closure);
    let saved = *p.add(GEN_SAVED);
    let n = *ptr(saved).add(1) as usize;
    std::ptr::copy_nonoverlapping(vm.regs, ptr(saved).add(2), n);
    let body = &*(*ptr((*vm.fp).closure).add(FUN_BODY) as *const Body);
    drop_dead(vm, body, ret, saved);
    *p.add(GEN_STATE) = int(WAITING);
    *p.add(GEN_RESUME) = int(ret.offset_from(vm.code.as_ptr()) as i32);
    *p.add(GEN_DST) = delivery(at, mode);
    // A delegating generator forwards its inner iterator's result whole.
    let out = if argc > 1 && *args.add(1) == TRUE {
        value
    } else {
        result(vm, value, false)
    };
    *r.dst = out;
    vm.regs = r.regs;
    vm.fp = vm.fp.sub(2);
    after(vm, r.ret_pc);
    Ok(r.ret_pc)
}

/// `next`, `return` and `throw` as `kind` 0, 1 and 2: the generator's
/// registers come back above the caller's and it runs on from its yield.
pub unsafe fn resume(
    vm: &mut Vm,
    dst: *mut V,
    this: V,
    args: *mut V,
    argc: usize,
    ret: *mut u64,
    kind: i32,
) -> Run<*mut u64> {
    if !is_kind(this, K_GEN) {
        return Err(vm.type_error("resuming a value that is not a generator"));
    }
    let sent = if argc > 0 { *args } else { UNDEF };
    let mut state = as_int(*ptr(this).add(GEN_STATE));
    if state == FRESH && kind != 0 {
        *ptr(this).add(GEN_STATE) = int(DONE);
        state = DONE;
    }
    if state == RUNNING {
        return Err(vm.type_error("the generator is already running"));
    }
    if state == DONE {
        if kind == 2 {
            return Err(sent);
        }
        vm.make_room(8)?;
        let value = if kind == 1 && argc > 0 { *args } else { UNDEF };
        *dst = result(vm, value, true);
        after(vm, ret);
        return Ok(ret);
    }
    let p = ptr(this);
    let saved = *p.add(GEN_SAVED);
    let n = *ptr(saved).add(1) as usize;
    let base = vm.frame_top();
    if base.add(n + 64) > vm.stack_limit || vm.fp.add(2) > vm.frames_limit {
        return Err(vm.type_error("RangeError: the stack is full"));
    }
    std::ptr::copy_nonoverlapping(ptr(saved).add(2), base, n);
    let delivery = as_int(*p.add(GEN_DST));
    *base.offset((delivery & 0xffff) as isize) = sent;
    if delivery >> 16 != 0 {
        *base.add((delivery >> 16) as usize - 1) = int(kind);
    }
    let record = vm.fp.add(1);
    *record = Frame {
        ret_pc: ret,
        regs: vm.regs,
        dst,
        closure: this,
        argc: UNDEF,
    };
    *record.add(1) = Frame {
        ret_pc: vm.gen_fix,
        regs: vm.regs,
        dst: &mut (*record).argc,
        closure: *p.add(GEN_CLOSURE),
        argc: as_int(*p.add(GEN_ARGC)) as u64,
    };
    vm.fp = record.add(1);
    vm.regs = base;
    vm.resume_kind = kind;
    *p.add(GEN_STATE) = int(RUNNING);
    let pc = vm
        .code
        .as_mut_ptr()
        .offset(as_int(*p.add(GEN_RESUME)) as isize);
    after(vm, pc);
    Ok(pc)
}

/// The generator's function has returned into its caller record: the
/// resumer takes `{ value, done: true }`.
pub unsafe fn finish(vm: &mut Vm) -> Run<*mut u64> {
    vm.make_room(8)?;
    let r = *vm.fp;
    *ptr(r.closure).add(GEN_STATE) = int(DONE);
    *ptr(r.closure).add(GEN_SAVED) = UNDEF;
    if vm.is_async_gen(r.closure) {
        // An async generator's end answers its oldest request done, and
        // every later one.
        let g = r.closure;
        vm.scratch.push(g);
        let settled = vm
            .settle_request(g, r.argc, true, false)
            .and_then(|_| vm.finish_requests(*vm.scratch.last().unwrap()));
        vm.scratch.pop();
        settled?;
        let r = *vm.fp;
        *r.dst = UNDEF;
        vm.regs = r.regs;
        vm.fp = vm.fp.sub(1);
        after(vm, r.ret_pc);
        return Ok(r.ret_pc);
    }
    if let Some(p) = vm.async_promise(r.closure) {
        // An async function's return resolves its promise, which whoever
        // resumed it is answered.
        vm.scratch.push(p);
        let resolved = vm.resolve_promise(p, r.argc);
        let p = vm.scratch.pop().unwrap();
        resolved?;
        let r = *vm.fp;
        *r.dst = p;
        vm.regs = r.regs;
        vm.fp = vm.fp.sub(1);
        after(vm, r.ret_pc);
        return Ok(r.ret_pc);
    }
    let out = result(vm, r.argc, true);
    *r.dst = out;
    vm.regs = r.regs;
    vm.fp = vm.fp.sub(1);
    after(vm, r.ret_pc);
    Ok(r.ret_pc)
}

pub unsafe fn resume_kind(vm: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    Ok(int(vm.resume_kind))
}
