//! A dispatch core in assembler for x86-64: the hottest simple instructions
//! of the block-fuel configuration, each a handler of the table form's
//! signature that ends in its own indirect jump through the table.
//!
//! The handlers take the table form's five arguments in the registers the
//! C calling convention gives them and keep them there: the program counter
//! in `rdi`, the register base in `rsi`, the frame in `rdx`, the realm in
//! `rcx`, the fuel in `r8`. They use `rax`, `r9`, `r10` and `r11` and no
//! stack.
//!
//! What makes every block here sound: a handler reads and writes register
//! slots only at the indices its instruction names, which the verifier holds
//! below the frame's register count; it follows a pointer only out of a
//! value whose tag it has checked; and it changes no register slot, record,
//! frame or argument register before its last check that can fail. A check
//! that fails jumps to the Rust handler of the same instruction with the
//! five arguments as they arrived, so that handler runs the instruction
//! from its start: every slow path, every refusal and every stop is the
//! Rust handler's.
use crate::heap::{Body, Frame, Vm};
use crate::interp::{Handler, Table, ASM, FUEL_BLOCK, MEM};
use crate::load::*;
use crate::value::V;
use core::arch::naked_asm;
use core::mem::offset_of;
use exact_js_vm_api::bytecode::Op;

/// The one configuration this core is written for.
pub const CORE: u32 = FUEL_BLOCK | MEM | ASM;
/// The table the handlers dispatch through, and the Rust handlers they fall
/// back to.
pub static TABLE: [Handler; HANDLERS] = Table::<CORE>::TABLE;
pub static RUST: [Handler; OPS] = Table::<CORE>::RUST;

/// Decodes the instruction at the program counter and jumps to its handler.
macro_rules! next {
    () => {
        "movzx eax, word ptr [rdi]\nlea r9, [rip + {table}]\njmp qword ptr [r9 + rax*8]"
    };
}
/// Leaves for the Rust handler of this instruction, the arguments untouched.
macro_rules! back {
    () => {
        "lea r9, [rip + {rust}]\njmp qword ptr [r9 + {op}*8]"
    };
}
/// Stores `r9` in the register the instruction's first operand names.
macro_rules! put {
    () => {
        "movzx eax, word ptr [rdi + 2]\nmov [rsi + rax*8], r9"
    };
}
/// Loads the second operand's register into `r9` and the third's into `r10`
/// and leaves for label 9 unless both are integers.
macro_rules! two_ints {
    () => {
        "movzx eax, word ptr [rdi + 4]
        mov r9, [rsi + rax*8]
        movzx eax, word ptr [rdi + 6]
        mov r10, [rsi + rax*8]
        mov r11, r9
        shr r11, 32
        cmp r11d, 0xfff90000
        jne 9f
        mov r11, r10
        shr r11, 32
        cmp r11d, 0xfff90000
        jne 9f"
    };
}
/// Leaves `r9` as the record the second operand's register points to, or
/// leaves for label 9 when it holds no record.
macro_rules! record {
    ($at:literal) => {
        concat!(
            "movzx eax, word ptr [rdi + ",
            $at,
            "]
            mov r9, [rsi + rax*8]
            mov r10, r9
            shr r10, 48
            cmp r10d, 0xffff
            jne 9f
            shl r9, 16
            shr r9, 16"
        )
    };
}

/// A handler that cannot fail.
macro_rules! plain {
    ($name:ident, $($body:expr),+ $(; $($k:ident = $v:expr),+)?) => {
        /// # Safety
        /// The module's opening comment.
        #[cfg(panic = "unwind")]
        #[unsafe(naked)]
        pub unsafe extern "C-unwind" fn $name(_: *mut u64, _: *mut V, _: *mut Frame, _: *mut Vm, _: i64) {
            naked_asm!($($body,)+ next!(), table = sym TABLE $($(, $k = const $v)+)?)
        }
        /// # Safety
        /// The module's opening comment.
        #[cfg(not(panic = "unwind"))]
        #[unsafe(naked)]
        pub unsafe extern "C" fn $name(_: *mut u64, _: *mut V, _: *mut Frame, _: *mut Vm, _: i64) {
            naked_asm!($($body,)+ next!(), table = sym TABLE $($(, $k = const $v)+)?)
        }
    };
}
/// A handler with a fallback at label 9.
macro_rules! checked {
    ($name:ident, $op:expr, $($body:expr),+ $(; $($k:ident = $v:expr),+)?) => {
        /// # Safety
        /// The module's opening comment.
        #[cfg(panic = "unwind")]
        #[unsafe(naked)]
        pub unsafe extern "C-unwind" fn $name(_: *mut u64, _: *mut V, _: *mut Frame, _: *mut Vm, _: i64) {
            naked_asm!($($body,)+ next!(), "9:", back!(),
                table = sym TABLE, rust = sym RUST, op = const $op $($(, $k = const $v)+)?)
        }
        /// # Safety
        /// The module's opening comment.
        #[cfg(not(panic = "unwind"))]
        #[unsafe(naked)]
        pub unsafe extern "C" fn $name(_: *mut u64, _: *mut V, _: *mut Frame, _: *mut Vm, _: i64) {
            naked_asm!($($body,)+ next!(), "9:", back!(),
                table = sym TABLE, rust = sym RUST, op = const $op $($(, $k = const $v)+)?)
        }
    };
}

plain!(
    move_,
    "movzx eax, word ptr [rdi + 4]",
    "mov r9, [rsi + rax*8]",
    put!(),
    "add rdi, 8"
);
plain!(
    load_undef,
    "mov r9, 0xfffb000000000000",
    put!(),
    "add rdi, 8"
);
plain!(
    load_null,
    "mov r9, 0xfffc000000000000",
    put!(),
    "add rdi, 8"
);
plain!(
    load_int,
    "mov r9d, dword ptr [rdi + 4]",
    "mov r10, 0xfff9000000000000",
    "or r9, r10",
    put!(),
    "add rdi, 8"
);
plain!(
    load_bool,
    "xor r9d, r9d",
    "cmp dword ptr [rdi + 4], 0",
    "setne r9b",
    "mov r10, 0xfffa000000000000",
    "or r9, r10",
    put!(),
    "add rdi, 8"
);
// A constant, or a core global, is the instruction's second word.
plain!(load_const, "mov r9, [rdi + 8]", put!(), "add rdi, 16");
plain!(
    load_global,
    "mov eax, dword ptr [rdi + 4]",
    "mov r9, [rcx + {globals}]",
    "mov r9, [r9 + rax*8]",
    put!(),
    "add rdi, 8";
    globals = offset_of!(Vm, globals)
);
// The running closure's record is the frame's fourth word; its upvalues
// begin at its seventh.
plain!(
    load_upvalue,
    "mov r9, [rdx + {closure}]",
    "shl r9, 16",
    "shr r9, 16",
    "mov eax, dword ptr [rdi + 4]",
    "mov r9, [r9 + rax*8 + {upvalues}]",
    put!(),
    "add rdi, 8";
    closure = offset_of!(Frame, closure),
    upvalues = crate::heap::FUN_UPVALUES * 8
);
plain!(
    load_closure,
    "mov r9, [rdx + {closure}]",
    put!(),
    "add rdi, 8";
    closure = offset_of!(Frame, closure)
);
// The compiler reads a cell only from a register that holds one.
plain!(
    load_cell,
    "movzx eax, word ptr [rdi + 4]",
    "mov r9, [rsi + rax*8]",
    "shl r9, 16",
    "shr r9, 16",
    "mov r9, [r9 + 8]",
    put!(),
    "add rdi, 8"
);

// A block's charge: the fuel left after it is made in a scratch register and
// becomes the fuel only when it is not negative.
checked!(
    fuel,
    X_FUEL,
    "mov eax, dword ptr [rdi + 4]",
    "mov r10, r8",
    "sub r10, rax",
    "js 9f",
    "add rdi, 8",
    "mov r8, r10"
);
checked!(
    jump,
    Op::Jump as u16,
    "movzx eax, word ptr [rdi + 2]",
    "mov r10, r8",
    "sub r10, rax",
    "js 9f",
    "movsxd rax, dword ptr [rdi + 4]",
    "lea rdi, [rdi + rax*8]",
    "mov r8, r10"
);
/// A conditional jump: `$skip` is the condition code under which the
/// tested bit means falling through. A boolean's truth is its low bit; a
/// record is true; undefined, null and a hole are false; an integer is true
/// unless it is zero. A double's truth and text's are the Rust handler's.
macro_rules! branch {
    ($name:ident, $op:expr, $skip:literal) => {
        checked!(
            $name,
            $op,
            "movzx eax, word ptr [rdi + 2]",
            "mov r9, [rsi + rax*8]",
            "mov r10, r9",
            "shr r10, 48",
            "cmp r10d, 0xfffa",
            "jne 6f",
            "5:",
            "mov r10, [rdi + 8]",
            "test r9b, 1",
            concat!($skip, " 2f"),
            "mov eax, r10d",
            "mov r11, r8",
            "sub r11, rax",
            "js 9f",
            "movsxd rax, dword ptr [rdi + 4]",
            "lea rdi, [rdi + rax*8]",
            "mov r8, r11",
            next!(),
            "2:",
            "shr r10, 32",
            "mov r11, r8",
            "sub r11, r10",
            "js 9f",
            "add rdi, 16",
            "mov r8, r11",
            next!(),
            "6:",
            "cmp r10d, 0xffff",
            "je 4f",
            "lea eax, [r10 - 0xfffb]",
            "cmp eax, 2",
            "jbe 3f",
            "mov r10, r9",
            "shr r10, 32",
            "cmp r10d, 0xfff90000",
            "jne 9f",
            "test r9d, r9d",
            "setne r9b",
            "jmp 5b",
            "3:",
            "xor r9d, r9d",
            "jmp 5b",
            "4:",
            "mov r9d, 1",
            "jmp 5b"
        );
    };
}
branch!(jump_if_false, Op::JumpIfFalse as u16, "jnz");
branch!(jump_if_true, Op::JumpIfTrue as u16, "jz");

/// Integer arithmetic that leaves on overflow, and the bit operations.
macro_rules! arith {
    ($name:ident, $op:expr, $($ins:literal),+) => {
        checked!(
            $name,
            $op,
            two_ints!(),
            $($ins,)+
            "mov r10, 0xfff9000000000000",
            "or r9, r10",
            put!(),
            "add rdi, 8"
        );
    };
}
arith!(add, Op::Add as u16, "add r9d, r10d", "jo 9f");
arith!(increment, Op::Increment as u16, "add r9d, r10d", "jo 9f");
arith!(sub, Op::Sub as u16, "sub r9d, r10d", "jo 9f");
arith!(decrement, Op::Decrement as u16, "sub r9d, r10d", "jo 9f");
arith!(bit_and, Op::BitAnd as u16, "and r9d, r10d");
arith!(bit_or, Op::BitOr as u16, "or r9d, r10d");
arith!(bit_xor, Op::BitXor as u16, "xor r9d, r10d");

macro_rules! compare {
    ($name:ident, $op:expr, $set:literal) => {
        checked!(
            $name,
            $op,
            two_ints!(),
            "xor r11d, r11d",
            "cmp r9d, r10d",
            concat!($set, " r11b"),
            "mov r9, 0xfffa000000000000",
            "or r9, r11",
            put!(),
            "add rdi, 8"
        );
    };
}
compare!(lt, Op::Lt as u16, "setl");
compare!(le, Op::Le as u16, "setle");
compare!(gt, Op::Gt as u16, "setg");
compare!(ge, Op::Ge as u16, "setge");

// Equal bits are equal unless they are a double's (a NaN is not itself).
// Of different bits: two integers differ; two numbers of which one is a
// double are the Rust handler's; two interned strings differ, and other
// text is the Rust handler's; any other two values differ.
checked!(
    strict_eq,
    Op::StrictEq as u16,
    "movzx eax, word ptr [rdi + 4]",
    "mov r9, [rsi + rax*8]",
    "movzx eax, word ptr [rdi + 6]",
    "mov r10, [rsi + rax*8]",
    "mov r11, r9",
    "shr r11, 48",
    "cmp r9, r10",
    "jne 2f",
    "cmp r11d, 0xfff9",
    "jb 9f",
    "mov r9, 0xfffa000000000001",
    "jmp 4f",
    "2:",
    "mov rax, r10",
    "shr rax, 48",
    "cmp r11d, 0xfff9",
    "ja 5f",
    "cmp eax, 0xfff9",
    "ja 3f",
    "mov r11, r9",
    "shr r11, 32",
    "cmp r11d, 0xfff90000",
    "jne 9f",
    "mov r11, r10",
    "shr r11, 32",
    "cmp r11d, 0xfff90000",
    "jne 9f",
    "jmp 3f",
    "5:",
    "cmp r11d, 0xfffe",
    "jne 3f",
    "cmp eax, 0xfffe",
    "jne 3f",
    "shl r9, 16",
    "shr r9, 16",
    "shl r10, 16",
    "shr r10, 16",
    "mov r9, [r9]",
    "and r9, [r10]",
    "shr r9, 32",
    "and r9d, {both}",
    "cmp r9d, {interned}",
    "jne 9f",
    "3:",
    "mov r9, 0xfffa000000000000",
    "4:",
    put!(),
    "add rdi, 8";
    both = 0xff | (crate::heap::F_INTERNED << 8),
    interned = crate::heap::K_STR as u64 | (crate::heap::F_INTERNED << 8)
);
checked!(
    not,
    Op::Not as u16,
    "movzx eax, word ptr [rdi + 4]",
    "mov r9, [rsi + rax*8]",
    "mov r10, r9",
    "shr r10, 48",
    "cmp r10d, 0xfffa",
    "jne 9f",
    "xor r9, 1",
    put!(),
    "add rdi, 8"
);
plain!(
    is_object,
    "movzx eax, word ptr [rdi + 4]",
    "mov r10, [rsi + rax*8]",
    "shr r10, 48",
    "xor r9d, r9d",
    "cmp r10d, 0xffff",
    "sete r9b",
    "mov r10, 0xfffa000000000000",
    "or r9, r10",
    put!(),
    "add rdi, 8"
);
// The compiler stores to a cell only through a register that holds one.
plain!(
    store_cell,
    "movzx eax, word ptr [rdi + 2]",
    "mov r9, [rsi + rax*8]",
    "shl r9, 16",
    "shr r9, 16",
    "movzx eax, word ptr [rdi + 4]",
    "mov r10, [rsi + rax*8]",
    "mov [r9 + 8], r10",
    "add rdi, 8"
);
// A binding still in its dead zone holds the marker the global names.
checked!(
    check_binding,
    Op::CheckBinding as u16,
    "movzx eax, word ptr [rdi + 2]",
    "mov r9, [rsi + rax*8]",
    "mov eax, dword ptr [rdi + 4]",
    "mov r10, [rcx + {globals}]",
    "cmp r9, [r10 + rax*8]",
    "je 9f",
    "add rdi, 16";
    globals = offset_of!(Vm, globals)
);
// A remainder of a non-negative integer by a positive one. The division
// borrows `rdx`, which holds the frame, and gives it back.
checked!(
    modulo,
    Op::Mod as u16,
    two_ints!(),
    "test r9d, r9d",
    "js 9f",
    "test r10d, r10d",
    "jle 9f",
    "mov r11, rdx",
    "mov eax, r9d",
    "xor edx, edx",
    "div r10d",
    "mov r9d, edx",
    "mov rdx, r11",
    "mov r10, 0xfff9000000000000",
    "or r9, r10",
    put!(),
    "add rdi, 8"
);
// An element of an array at an integer index below its length that is no
// hole: the array's fourth word is its length, its third its elements.
checked!(
    get_elem,
    Op::GetElem as u16,
    record!("4"),
    "movzx eax, word ptr [rdi + 6]",
    "mov r10, [rsi + rax*8]",
    "mov r11, r10",
    "shr r11, 32",
    "cmp r11d, 0xfff90000",
    "jne 9f",
    "cmp byte ptr [r9 + 4], {arr}",
    "jne 9f",
    "mov r10d, r10d",
    "cmp r10, [r9 + 24]",
    "jae 9f",
    "mov r9, [r9 + 16]",
    "shl r9, 16",
    "shr r9, 16",
    "mov r9, [r9 + r10*8 + 16]",
    "mov r11, 0xfffd000000000000",
    "cmp r9, r11",
    "je 9f",
    put!(),
    "add rdi, 8";
    arr = crate::heap::K_ARR
);
checked!(
    set_elem,
    Op::SetElem as u16,
    record!("2"),
    "movzx eax, word ptr [rdi + 4]",
    "mov r10, [rsi + rax*8]",
    "mov r11, r10",
    "shr r11, 32",
    "cmp r11d, 0xfff90000",
    "jne 9f",
    "cmp byte ptr [r9 + 4], {arr}",
    "jne 9f",
    "mov r10d, r10d",
    "cmp r10, [r9 + 24]",
    "jae 9f",
    "mov r9, [r9 + 16]",
    "shl r9, 16",
    "shr r9, 16",
    "movzx eax, word ptr [rdi + 6]",
    "mov r11, [rsi + rax*8]",
    "mov [r9 + r10*8 + 16], r11",
    "add rdi, 8";
    arr = crate::heap::K_ARR
);
// The length of an array read as a property.
checked!(
    get_len,
    X_GET_LEN,
    record!("4"),
    "cmp byte ptr [r9 + 4], {arr}",
    "jne 9f",
    "mov r9d, dword ptr [r9 + 24]",
    "mov r10, 0xfff9000000000000",
    "or r9, r10",
    put!(),
    "add rdi, 32";
    arr = crate::heap::K_ARR
);
// A read at a site of two shapes: the first shape and its slot code are
// the high half of the second word and the low half of the third, the
// second shape and its code the high half of the third and the low half of
// the fourth. A code of zero is a property no record on the chain has,
// good while the epoch in the fourth word's high half stands.
checked!(
    get_two,
    X_GET_TWO,
    record!("4"),
    "mov eax, dword ptr [r9]",
    "movsxd r11, dword ptr [rdi + 16]",
    "cmp eax, dword ptr [rdi + 12]",
    "je 5f",
    "movsxd r11, dword ptr [rdi + 24]",
    "cmp eax, dword ptr [rdi + 20]",
    "jne 9f",
    "5:",
    "test r11, r11",
    "jg 2f",
    "js 3f",
    "mov eax, dword ptr [rdi + 28]",
    "cmp eax, dword ptr [rcx + {epoch}]",
    "jne 9f",
    "mov r9, 0xfffb000000000000",
    "jmp 4f",
    "2:",
    "mov r9, [r9 + r11*8]",
    "jmp 4f",
    "3:",
    "not r11",
    "mov r9, [r9 + 8]",
    "shl r9, 16",
    "shr r9, 16",
    "mov r9, [r9 + r11*8 + 16]",
    "4:",
    put!(),
    "add rdi, 32";
    epoch = offset_of!(Vm, epoch)
);

// A read at a site of one shape: the cached shape is the high half of the
// second word, the slot code the low half of the third; a negative code is
// a slot of the record's overflow store.
checked!(
    get_own,
    X_GET_OWN,
    record!("4"),
    "mov eax, dword ptr [r9]",
    "cmp eax, dword ptr [rdi + 12]",
    "jne 9f",
    "movsxd rax, dword ptr [rdi + 16]",
    "test rax, rax",
    "js 2f",
    "mov r9, [r9 + rax*8]",
    "3:",
    put!(),
    "add rdi, 32",
    next!(),
    "2:",
    "not rax",
    "mov r9, [r9 + 8]",
    "shl r9, 16",
    "shr r9, 16",
    "mov r9, [r9 + rax*8 + 16]",
    "jmp 3b"
);
checked!(
    set_own,
    X_SET_OWN,
    record!("2"),
    "mov eax, dword ptr [r9]",
    "cmp eax, dword ptr [rdi + 12]",
    "jne 9f",
    "movzx eax, word ptr [rdi + 4]",
    "mov r10, [rsi + rax*8]",
    "movsxd rax, dword ptr [rdi + 16]",
    "test rax, rax",
    "js 2f",
    "mov [r9 + rax*8], r10",
    "add rdi, 32",
    next!(),
    "2:",
    "not rax",
    "mov r9, [r9 + 8]",
    "shl r9, 16",
    "shr r9, 16",
    "mov [r9 + rax*8 + 16], r10",
    "add rdi, 32"
);
// A read answered by a record on the prototype chain: the fourth word is
// the slot's address, good while the shape and the epoch stand.
checked!(
    get_proto,
    X_GET_PROTO,
    record!("4"),
    "mov eax, dword ptr [r9]",
    "cmp eax, dword ptr [rdi + 12]",
    "jne 9f",
    "mov eax, dword ptr [rdi + 20]",
    "cmp eax, dword ptr [rcx + {epoch}]",
    "jne 9f",
    "mov r9, [rdi + 24]",
    "mov r9, [r9]",
    put!(),
    "add rdi, 32";
    epoch = offset_of!(Vm, epoch)
);
// A read at a site of many shapes, from the realm's table of recent
// lookups: the entry is shape, key, slot code and epoch.
checked!(
    get_many,
    X_GET_MANY,
    record!("4"),
    "mov r10d, dword ptr [r9]",
    "imul eax, r10d, -1640531535",
    "imul r11d, dword ptr [rdi + 8], -2048144789",
    "xor eax, r11d",
    "shr eax, 20",
    "and eax, {mask}",
    "shl eax, 4",
    "add rax, [rcx + {probes}]",
    "cmp dword ptr [rax], r10d",
    "jne 9f",
    "mov r11d, dword ptr [rdi + 8]",
    "cmp dword ptr [rax + 4], r11d",
    "jne 9f",
    "movsxd r11, dword ptr [rax + 8]",
    "test r11, r11",
    "jg 2f",
    "js 3f",
    "mov r11d, dword ptr [rax + 12]",
    "cmp r11d, dword ptr [rcx + {epoch}]",
    "jne 9f",
    "mov r9, 0xfffb000000000000",
    "jmp 4f",
    "2:",
    "mov r9, [r9 + r11*8]",
    "jmp 4f",
    "3:",
    "not r11",
    "mov r9, [r9 + 8]",
    "shl r9, 16",
    "shr r9, 16",
    "mov r9, [r9 + r11*8 + 16]",
    "4:",
    put!(),
    "add rdi, 32";
    mask = crate::heap::PROBES - 1,
    probes = offset_of!(Vm, probes),
    epoch = offset_of!(Vm, epoch)
);

// A return: the continuation block's charge is the high half of the word
// before the return address, and is made before the frame is left.
checked!(
    return_,
    Op::Return as u16,
    "movzx eax, word ptr [rdi + 2]",
    "mov r9, [rsi + rax*8]",
    "mov r10, [rdx + {ret_pc}]",
    "mov eax, dword ptr [r10 - 4]",
    "mov r11, r8",
    "sub r11, rax",
    "js 9f",
    "mov rax, [rdx + {dst}]",
    "mov [rax], r9",
    "mov rsi, [rdx + {regs}]",
    "mov rdi, r10",
    "sub rdx, {frame}",
    "mov r8, r11";
    ret_pc = offset_of!(Frame, ret_pc),
    dst = offset_of!(Frame, dst),
    regs = offset_of!(Frame, regs),
    frame = size_of::<Frame>()
);

// A call of a closure whose arguments sit in a window no later instruction
// reads: the callee's registers are the window. Every check comes first,
// the callee's entry charge last of them; then the frame is written, the
// registers the callee reads before writing are filled, and the argument
// registers become the callee's.
checked!(
    call_method,
    Op::CallMethod as u16,
    "movzx eax, word ptr [rdi + 4]",
    "mov r9, [rsi + rax*8]",
    "mov r10, r9",
    "shr r10, 48",
    "cmp r10d, 0xffff",
    "jne 9f",
    "mov r11d, dword ptr [rdi + 8]",
    "test r11d, r11d",
    "jns 9f",
    "shl r9, 16",
    "shr r9, 16",
    "cmp byte ptr [r9 + 4], {fun}",
    "jne 9f",
    "mov r10, [r9 + {body}]",
    "cmp byte ptr [r10 + {keep}], 0",
    "jne 9f",
    "movzx eax, word ptr [rdi + 6]",
    "lea rax, [rsi + rax*8]",
    "mov r11d, dword ptr [r10 + {nregs}]",
    "lea r11, [rax + r11*8]",
    "cmp r11, [rcx + {stack_limit}]",
    "ja 9f",
    "mov r11d, dword ptr [r10 + {entry}]",
    "mov r9, r8",
    "sub r9, r11",
    "js 9f",
    "mov r8, r9",
    "lea r11, [rdi + 16]",
    "mov [rdx + {frame} + {ret_pc}], r11",
    "mov [rdx + {frame} + {regs}], rsi",
    "movzx r11d, word ptr [rdi + 2]",
    "lea r11, [rsi + r11*8]",
    "mov [rdx + {frame} + {dst}], r11",
    "movzx r11d, word ptr [rdi + 4]",
    "mov r11, [rsi + r11*8]",
    "mov [rdx + {frame} + {closure}], r11",
    "mov r9d, dword ptr [rdi + 8]",
    "shr r9d, 16",
    "and r9d, 0x7fff",
    "inc r9d",
    "mov [rdx + {frame} + {argc}], r9",
    "add rdx, {frame}",
    "mov rsi, rax",
    "mov rdi, [r10 + {code}]",
    "mov r11d, dword ptr [r10 + {fill}]",
    "mov rax, 0xfffb000000000000",
    "cmp r9, r11",
    "jae 3f",
    "2:",
    "mov [rsi + r9*8], rax",
    "inc r9",
    "cmp r9, r11",
    "jb 2b",
    "3:";
    fun = crate::heap::K_FUN,
    body = crate::heap::FUN_BODY * 8,
    keep = offset_of!(Body, keep_args),
    nregs = offset_of!(Body, nregs),
    stack_limit = offset_of!(Vm, stack_limit),
    entry = offset_of!(Body, entry_cost),
    frame = size_of::<Frame>(),
    ret_pc = offset_of!(Frame, ret_pc),
    regs = offset_of!(Frame, regs),
    dst = offset_of!(Frame, dst),
    closure = offset_of!(Frame, closure),
    argc = offset_of!(Frame, argc),
    code = offset_of!(Body, code),
    fill = offset_of!(Body, fill)
);

/// The Rust table with this core's handlers in their instructions' places.
pub const fn patched(mut t: [Handler; OPS]) -> [Handler; OPS] {
    t[Op::Move as usize] = move_;
    t[Op::LoadUndef as usize] = load_undef;
    t[Op::LoadNull as usize] = load_null;
    t[Op::LoadInt as usize] = load_int;
    t[Op::LoadBool as usize] = load_bool;
    t[Op::LoadConst as usize] = load_const;
    t[Op::CoreGlobal as usize] = load_const;
    t[Op::LoadGlobal as usize] = load_global;
    t[Op::LoadUpvalue as usize] = load_upvalue;
    t[Op::LoadClosure as usize] = load_closure;
    t[Op::LoadCell as usize] = load_cell;
    t[X_FUEL as usize] = fuel;
    t[Op::Jump as usize] = jump;
    t[Op::JumpIfFalse as usize] = jump_if_false;
    t[Op::JumpIfTrue as usize] = jump_if_true;
    t[Op::Add as usize] = add;
    t[Op::Increment as usize] = increment;
    t[Op::Sub as usize] = sub;
    t[Op::Decrement as usize] = decrement;
    t[Op::BitAnd as usize] = bit_and;
    t[Op::BitOr as usize] = bit_or;
    t[Op::BitXor as usize] = bit_xor;
    t[Op::Lt as usize] = lt;
    t[Op::Le as usize] = le;
    t[Op::Gt as usize] = gt;
    t[Op::Ge as usize] = ge;
    t[Op::StrictEq as usize] = strict_eq;
    t[Op::Not as usize] = not;
    t[Op::IsObject as usize] = is_object;
    t[Op::StoreCell as usize] = store_cell;
    t[Op::CheckBinding as usize] = check_binding;
    t[Op::Mod as usize] = modulo;
    t[Op::GetElem as usize] = get_elem;
    t[Op::SetElem as usize] = set_elem;
    t[X_GET_LEN as usize] = get_len;
    t[X_GET_TWO as usize] = get_two;
    t[X_GET_OWN as usize] = get_own;
    t[X_SET_OWN as usize] = set_own;
    t[X_GET_PROTO as usize] = get_proto;
    t[X_GET_MANY as usize] = get_many;
    t[Op::Return as usize] = return_;
    t[Op::CallMethod as usize] = call_method;
    t
}
