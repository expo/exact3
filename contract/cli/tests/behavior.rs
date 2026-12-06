//! The captured corpus observations and typed refusals (LLP 1177 §3).
//! Kept separate from CLI integration tests so the gate can run them alone.

#[path = "it/corpus.rs"]
mod corpus;

#[path = "read_after_write.rs"]
mod read_after_write;

#[path = "control_names.rs"]
mod control_names;

#[path = "behavior/conditional_attribute_selection.rs"]
mod conditional_attribute_selection;

#[path = "../../tests/account.rs"]
mod account;
