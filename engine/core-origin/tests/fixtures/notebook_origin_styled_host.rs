//! Notebook over its origin collection measured by a styled platform
//! (`engine/interim/tests/linking/origin_styled.rs`), constructed with Notebook's registry
//! selection through `Collecting::from_styled_selected`: the list's feedback entry, and no
//! seek, reply or request entry.
include!("notebook_host.rs");
include!("notebook_origin_styled.rs");

fn main() {
    let envelope = input(1);
    let selected = SelectedLinks::from_registry(
        links().into(),
        None,
        None,
        Some(SelectedLinks::LIST_FEEDBACK),
    );
    open(&envelope, selected);
}
