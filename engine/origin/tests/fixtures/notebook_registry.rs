// The origin Notebook sessions' registry: its rows are filled at run time, as an archive's
// are by the rows its host calls, so the compiler sees none of them.
fn registry(links: Links) -> Links {
    std::hint::black_box(links)
}
