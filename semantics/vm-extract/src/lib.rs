//! The shipped `runner/src/machine.rs`, compiled on its own so that Charon
//! extracts exactly that file (and the `Opcode` enum it names).
#![allow(missing_docs, rustdoc::broken_intra_doc_links)]

#[path = "../../../engine/api/src/host_seams/machine.rs"]
pub mod machine;
