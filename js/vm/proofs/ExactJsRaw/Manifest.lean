import ExactJsRaw.Obligations

/-! Generated from `js/vm/src/raw/ops.rs` by `extract_obligations.py`.
    Do not edit by hand. Every `unsafe` block in `js/vm/src/raw/ops.rs`
    must name a theorem in `ExactJsRaw.Obligations`; omitting one fails `lake build`. -/

namespace ExactJsRaw.Manifest

structure Entry where
  id : String
  category : String
  rustFn : String
  rustLine : Nat
  theoremName : String
  statement : String
  deriving Repr, DecidableEq

def entries : List Entry := [
  { id := "U01", category := "a", rustFn := "reg_get", rustLine := 35, theoremName := "thm_u01_reg_get", statement := "accepted(body) /\\ frame_layout(regs, base, body) -> reg_idx < body.registers <= regs.len()" },
  { id := "U02", category := "a", rustFn := "reg_set", rustLine := 42, theoremName := "thm_u02_reg_set", statement := "accepted(body) /\\ frame_layout(regs, base, body) -> dst_reg < body.registers <= regs.len()" },
  { id := "U03", category := "b", rustFn := "fetch_span", rustLine := 51, theoremName := "thm_u03_fetch_span", statement := "accepted(body) /\\ pc < body.code.len() /\\ remaining > 0 -> pc + min(span(code[pc]), remaining) <= body.code.len()" },
  { id := "U04", category := "b", rustFn := "table_get", rustLine := 63, theoremName := "thm_u04_table_get", statement := "accepted(prog) /\\ valid_tables(prog, realm) -> verified Const/Key/Global/Site/Wide/Reduction/Func index < table.len()" },
  { id := "U05", category := "b", rustFn := "global_set", rustLine := 70, theoremName := "thm_u05_global_set", statement := "accepted(prog) /\\ globals.len() == prog.globals -> StoreGlobal operand < globals.len()" },
  { id := "U06", category := "c", rustFn := "code_ptr_seek", rustLine := 78, theoremName := "thm_u06_code_ptr_seek", statement := "accepted(body) -> offset <= body.code.len() for entry pc, verified Target, step, and span end" },
  { id := "U07", category := "c", rustFn := "code_ptr_read", rustLine := 84, theoremName := "thm_u07_code_ptr_read", statement := "accepted(body) /\\ code_base <= ip < code_base + body.code.len() -> ip addresses initialized Word in live Program" },
  { id := "U08", category := "c", rustFn := "reg_ptr_get", rustLine := 90, theoremName := "thm_u08_reg_ptr_get", statement := "accepted(body) /\\ frame_layout /\\ live_fp(fp) -> reg_idx < body.registers <= window_len" },
  { id := "U09", category := "c", rustFn := "reg_ptr_set", rustLine := 96, theoremName := "thm_u09_reg_ptr_set", statement := "accepted(body) /\\ frame_layout /\\ exclusive_fp(fp) -> dst_reg < body.registers <= window_len" },
  { id := "U10", category := "d", rustFn := "decode_value", rustLine := 113, theoremName := "thm_u10_decode_value", statement := "valid_value(v) -> tags exhaustive /\\ (tag==0x7ffb => low_byte <= 1) /\\ (tag==0x7ffd => kind_byte < 35) /\\ decode(encode(x)) == x" },
  { id := "U11", category := "e", rustFn := "entry_bytes_unchecked", rustLine := 142, theoremName := "thm_u11_entry_bytes", statement := "live_handle(heap, id) -> id < entries.len() /\\ entries[id].is_some() /\\ valid_location(entry.loc, heap)" },
  { id := "U12", category := "e", rustFn := "word_read_unchecked", rustLine := 182, theoremName := "thm_u12_word_read", statement := "valid_record_layout(entry, bytes) /\\ guarded_slot(word_idx) -> (word_idx + 1) * 8 <= bytes.len()" },
  { id := "U13", category := "e", rustFn := "object_word_write_unchecked", rustLine := 196, theoremName := "thm_u13_word_write", statement := "live_handle(heap, id) /\\ valid_object_layout /\\ guarded_own_slot(word_idx) -> (word_idx + 1) * 8 <= record_len (after Arc::make_mut)" },
  { id := "U14", category := "c", rustFn := "frame_push_unchecked", rustLine := 249, theoremName := "thm_u14_frame_push", statement := "frames.len() < frames.capacity() -> ptr.add(frames.len()) is writable inside Vec allocation and len + 1 <= capacity" },
  { id := "U15", category := "c", rustFn := "frame_pop_ordinary_unchecked", rustLine := 260, theoremName := "thm_u15_frame_pop", statement := "depth > fast_return_floor >= boundary + 1 >= 1 -> frames.len() >= 2 /\\ frames[len - 1] and frames[len - 2] are initialized" },
  { id := "U16", category := "a", rustFn := "regs_fill_undef_and_set_len", rustLine := 277, theoremName := "thm_u16_regs_fill", statement := "start <= regs.len() /\\ start <= end <= regs.capacity() -> [start, end) is writable inside Vec allocation and all [0, end) are initialized" },
  { id := "U17", category := "a", rustFn := "regs_fill_prefix_and_set_len", rustLine := 298, theoremName := "thm_u17_skip_zero_write_before_read", statement := "start <= zero_end <= new_len <= init_len <= regs.capacity() /\\ accepted_wbr(body, rem) -> [0, new_len) are initialized in backing buffer and [zero_end, new_len) are overwritten by pure prefix before any read/GC/cut" }
]

theorem entry_count : entries.length = 17 := by rfl

-- Elaboration-time binding to every required theorem in ExactJsRaw.Obligations.
theorem check_U01 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u01_reg_get
  trivial
theorem check_U02 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u02_reg_set
  trivial
theorem check_U03 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u03_fetch_span
  trivial
theorem check_U04 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u04_table_get
  trivial
theorem check_U05 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u05_global_set
  trivial
theorem check_U06 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u06_code_ptr_seek
  trivial
theorem check_U07 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u07_code_ptr_read
  trivial
theorem check_U08 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u08_reg_ptr_get
  trivial
theorem check_U09 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u09_reg_ptr_set
  trivial
theorem check_U10 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u10_decode_value
  trivial
theorem check_U11 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u11_entry_bytes
  trivial
theorem check_U12 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u12_word_read
  trivial
theorem check_U13 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u13_word_write
  trivial
theorem check_U14 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u14_frame_push
  trivial
theorem check_U15 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u15_frame_pop
  trivial
theorem check_U16 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u16_regs_fill
  trivial
theorem check_U17 : True := by
  have _ := @ExactJsRaw.Obligations.thm_u17_skip_zero_write_before_read
  trivial

end ExactJsRaw.Manifest
