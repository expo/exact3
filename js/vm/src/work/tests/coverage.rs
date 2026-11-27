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
];

pub(super) const BUILTINS: &[(Group, Operation, Case)] = &[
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
];

// The URI codec exercises the emitted units in its own crate. Compiled
// programs in the conformance crate count iterator steps and callback work.
const PROGRAM_FIXTURES: &[(Group, Operation)] = &[
    (Group::Global, Operation::NewIterator),
    (Group::Global, Operation::EncodeUri),
    (Group::Global, Operation::EncodeUriComponent),
    (Group::Global, Operation::DecodeUri),
    (Group::Global, Operation::DecodeUriComponent),
    (Group::Errors, Operation::NewUriError),
    (Group::ErrorStack, Operation::GetStack),
    (Group::ErrorStack, Operation::SetStack),
    (Group::StaticIterator, Operation::From),
    (Group::StaticIterator, Operation::Concat),
    (Group::StaticIterator, Operation::Zip),
    (Group::StaticIterator, Operation::ZipKeyed),
    (Group::IteratorPrototype, Operation::IteratorToArray),
    (Group::IteratorPrototype, Operation::Reduce),
    (Group::IteratorPrototype, Operation::Every),
    (Group::IteratorPrototype, Operation::Some),
    (Group::IteratorPrototype, Operation::Find),
    (Group::IteratorPrototype, Operation::ForEach),
    (Group::IteratorPrototype, Operation::Map),
    (Group::IteratorPrototype, Operation::Filter),
    (Group::IteratorPrototype, Operation::Take),
    (Group::IteratorPrototype, Operation::Drop),
    (Group::IteratorPrototype, Operation::FlatMap),
    (Group::IteratorPrototype, Operation::Includes),
    (Group::IteratorPrototype, Operation::Join),
    (Group::IteratorPrototype, Operation::Chunks),
    (Group::IteratorPrototype, Operation::Windows),
    (Group::Normalize, Operation::Normalize),
    (Group::StaticTypedArray, Operation::From),
    (Group::StaticTypedArray, Operation::Of),
    (Group::StaticTypedArray, Operation::TypedArraySpecies),
    (Group::TypedArrayTag, Operation::TypedArrayTag),
    (Group::Array, Operation::FlatMap),
    (Group::StaticArray, Operation::Of),
    (Group::String, Operation::Substr),
    (Group::String, Operation::Anchor),
    (Group::String, Operation::Big),
    (Group::String, Operation::Blink),
    (Group::String, Operation::Bold),
    (Group::String, Operation::Fixed),
    (Group::String, Operation::FontColor),
    (Group::String, Operation::FontSize),
    (Group::String, Operation::Italics),
    (Group::String, Operation::Link),
    (Group::String, Operation::Small),
    (Group::String, Operation::Strike),
    (Group::String, Operation::Sub),
    (Group::String, Operation::Sup),
    (Group::Date, Operation::GetYear),
    (Group::Date, Operation::SetYear),
    (Group::StaticPromise, Operation::ArraySpecies),
    (Group::StaticPromise, Operation::AllKeyed),
    (Group::StaticPromise, Operation::AllSettledKeyed),
    (Group::StaticPromise, Operation::PromiseTry),
    (Group::StaticPromise, Operation::WithResolvers),
    (Group::StaticObject, Operation::GroupBy),
    (Group::StaticMap, Operation::GroupBy),
    (Group::Map, Operation::GetOrInsert),
    (Group::Map, Operation::GetOrInsertComputed),
    (Group::WeakMap, Operation::GetOrInsert),
    (Group::WeakMap, Operation::GetOrInsertComputed),
    (Group::Object, Operation::DefineGetter),
    (Group::Object, Operation::DefineSetter),
    (Group::Object, Operation::LookupGetter),
    (Group::Object, Operation::LookupSetter),
    (Group::Object, Operation::GetLegacyProto),
    (Group::Object, Operation::SetLegacyProto),
    (Group::Math, Operation::Acosh),
    (Group::Math, Operation::Asinh),
    (Group::Math, Operation::Atanh),
    (Group::Math, Operation::Cbrt),
    (Group::Math, Operation::Cosh),
    (Group::Math, Operation::Expm1),
    (Group::Math, Operation::Fround),
    (Group::Math, Operation::F16Round),
    (Group::Math, Operation::Log1p),
    (Group::Math, Operation::Sinh),
    (Group::Math, Operation::Tanh),
    (Group::Math, Operation::SumPrecise),
    (Group::IteratorWrapper, Operation::Next),
    (Group::IteratorWrapper, Operation::IteratorReturn),
    (Group::IteratorHelper, Operation::Next),
    (Group::IteratorHelper, Operation::IteratorReturn),
];

#[test]
fn counted_program_operations_are_registered_once() {
    for (index, &operation) in PROGRAM_FIXTURES.iter().enumerate() {
        assert!(!PROGRAM_FIXTURES[..index].contains(&operation));
        assert!((0..=u16::MAX)
            .filter_map(exact_js_builtins_core::identity)
            .any(|row| row == operation));
    }
}

// Existing gaps are fixed at the current registry sizes. Increasing a table
// requires a fixture. The test also rejects fixtures absent from either table.
// Every named built-in identity and every operator also runs at two sizes in
// js/conformance/tests/fuel_sweep.rs, which refuses fuel that does not grow
// with time spent.
// ToNumeric, Increment, Decrement, BitNot and BigIntLiteral are counted per
// case, at two sizes, in js/builtins/bigint/tests/semantics.rs.
const _: () = assert!(
    Op::ALL.len() - OPCODES.len() <= 99,
    "add a counted fixture for the new opcode"
);
const _: () = assert!(
    exact_js_builtins_core::REGISTERED_BUILTINS - BUILTINS.len() - PROGRAM_FIXTURES.len() <= 362,
    "add a counted fixture for the new built-in"
);
