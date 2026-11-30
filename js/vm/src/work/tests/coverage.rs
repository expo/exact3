use super::{Case, Group, Op, Operation};

pub(super) const OPCODES: &[(Op, Case)] = &[
    (Op::Eq, Case::StringEqual),
    (Op::StrictEq, Case::StringEqual),
    (Op::GetProp, Case::ShapeLookup),
    (Op::GetSuper, Case::ShapeLookup),
    (Op::HasProperty, Case::ShapeLookup),
    (Op::GetElem, Case::ElementIndex),
    (Op::DeleteProp, Case::DictionaryDelete),
    (Op::DeleteElem, Case::DictionaryDelete),
    (Op::NewModuleNamespace, Case::ModuleNamespace),
    (Op::CheckImportOptions, Case::ImportOptions),
    (Op::NewFunction, Case::NewFunction),
    (Op::DefineFields, Case::DefineFields),
    (Op::ArrayIterator, Case::ArrayIterator),
    (Op::NativeIterator, Case::NativeIterator),
    (Op::SpreadObject, Case::SpreadObject),
    (Op::Suspend, Case::Suspend),
    (Op::ArgumentCount, Case::ArgumentCount),
    (Op::Construct, Case::Construct),
    (Op::DefineField, Case::DefineField),
    (Op::PrivateField, Case::PrivateOp),
    (Op::PrivateGet, Case::PrivateOp),
    (Op::PrivateSet, Case::PrivateOp),
    (Op::PrivateHas, Case::PrivateOp),
    (Op::MaterializeIterator, Case::MaterializeIterator),
    (Op::IsForwardingThunk, Case::ForwardingThunk),
    (Op::CallStackClosure, Case::CallStackClosure),
    (Op::LazyArrayLen, Case::LazyArrayLen),
    (Op::EnsureArray, Case::EnsureArray),
    (Op::ObjectFromSpread, Case::ObjectFromSpread),
];

pub(super) const BUILTINS: &[(Group, Operation, Case)] = &[
    (Group::Array, Operation::At, Case::ArrayAt),
    (Group::StaticObject, Operation::Is, Case::StringEqual),
    (Group::StaticObject, Operation::Keys, Case::EnumerateKeys),
    (Group::StaticObject, Operation::Values, Case::EnumerateKeys),
    (Group::StaticObject, Operation::Entries, Case::EnumerateKeys),
    (
        Group::StaticObject,
        Operation::GetOwnPropertyNames,
        Case::EnumerateKeys,
    ),
    (
        Group::StaticObject,
        Operation::GetOwnPropertySymbols,
        Case::EnumerateKeys,
    ),
    (Group::Reflect, Operation::OwnKeys, Case::EnumerateKeys),
    (Group::Global, Operation::ArgumentCount, Case::ArgumentCount),
    (
        Group::StructuredClone,
        Operation::StructuredClone,
        Case::CloneBuffer,
    ),
];

// Existing gaps are fixed at the current registry sizes. Increasing a table
// requires a counted fixture. Every nameable built-in identity is credited
// only by a case that ran it (js/conformance/tests/fuel_sweep.rs,
// every_nameable_registry_identity_ran_in_a_case), and every one also runs
// at two sizes in the hourly sweep, which refuses fuel that does not grow
// with time spent.
// ToNumeric, Increment, Decrement, BitNot and BigIntLiteral are counted per
// case, at two sizes, in js/builtins/bigint/tests/semantics.rs.
const _: () = assert!(
    Op::ALL.len() - OPCODES.len() <= 99,
    "add a counted fixture for the new opcode"
);
const _: () = assert!(
    exact_js_builtins_core::REGISTERED_BUILTINS - BUILTINS.len() <= 447,
    "add a counted fixture for the new built-in"
);
