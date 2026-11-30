//! Generators: a suspended frame is its registers copied into a record.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

pub unsafe fn start(vm: &mut Vm) -> Run<*mut u64> {
    Err(vm.type_error("generators are left out"))
}
pub unsafe fn suspend(vm: &mut Vm, _: *mut V, _: V, _: *mut u64) -> Run<*mut u64> {
    Err(vm.type_error("generators are left out"))
}
pub unsafe fn resume_kind(vm: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    Ok(int(vm.resume_kind))
}
pub unsafe fn next(vm: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    Err(vm.type_error("generators are left out"))
}
pub unsafe fn threw(vm: &mut Vm) -> *mut u64 {
    let _ = vm;
    std::ptr::null_mut()
}
