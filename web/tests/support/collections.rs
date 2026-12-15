use std::path::Path;

// Until the web target carries the collection port, each of these sources must
// refuse for that reason, and no other source may refuse for it.
const UNPUBLISHED: &[&str] = &[
    "apps/notes/fixtures/local/app.contract",
    "apps/notes/release/app.contract",
    "contract/corpus/origin-collection-set.contract",
    "contract/corpus/origin-collection.contract",
];

pub(crate) const PORT: &str = "this target cannot open the origin collection";

pub(crate) fn port(d: &exact_diag::Diagnostic) -> bool {
    d.id == "web.input-invalid" && d.message.starts_with(PORT)
}

pub(crate) fn unpublished(source: &Path) -> Option<&'static str> {
    UNPUBLISHED
        .iter()
        .any(|name| Path::new(name) == source)
        .then_some("an origin collection: the web build carries no collection port")
}
