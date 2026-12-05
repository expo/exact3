// The origin Notebook sessions' registry: its rows are filled at run time, as an archive's
// are by the rows its host calls, so the compiler sees none of them.
fn registry(links: Links) -> SelectedLinks<exact_engine_origin::OriginSource> {
    use std::hint::black_box;
    SelectedLinks::from_registry(
        black_box(links.into()),
        black_box(None),
        black_box(None),
        black_box(Some(SelectedLinks::LIST_FEEDBACK)),
    )
}
