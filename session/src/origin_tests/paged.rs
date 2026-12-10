//! A paged app in the development session: its envelope is read with its paging, and the
//! partition's worker runs the paged writer, which answers the screen's open and read; the
//! page loop asks the first page. A reader without paging refuses the envelope, and the
//! flat writer refuses a page, so either would end the start here.
use super::*;

const PAGED: &str = r#"type Product = {
  id: number,
  title: string,
}
source products() -> Product[]:
  url "https://products.example/items"
  pointer "/items"
  next from "/next" query "cursor"
  max-pages 4
collection items: Product key id from products():
  order (id)
component Products:
  view:
    column:
      list virtualized=true height=384 estimated-item-height=48 testId="items":
        for item in items:
          row height=48 testId=`row-${item.id}`:
            text item.title
"#;

#[test]
fn a_paged_app_starts_on_the_paged_writer() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("app");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("app.contract"), PAGED).unwrap();
    let manifest = r#"{"name": "Pages", "app": {"id": "dev.exact.pages", "name": "Pages"}}"#;
    std::fs::write(source.join("app.json"), manifest).unwrap();
    let session = launched_at(&source, &scratch.path().join("data"), Counting).unwrap();
    let count = session.count.get();
    assert!(count.posts > 0, "the screen's open and read are posted");
    assert_eq!(count.answers, count.posts, "the paged writer answers each");
    let pages = session.engine.collecting().page_counts();
    assert_eq!(pages.map(|counts| counts.requests), Some(1));
}
