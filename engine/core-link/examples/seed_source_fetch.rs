#[path = "../tests/fixtures/products/run.rs"]
mod run;
fn main() {
    run::product!(exact_core_plan::Links {
        data: Some(&exact_core_plan::SOURCES.with_members().with_viewport()),
        regions: Some(exact_core_plan::KEYED_REGIONS),
        fetches: Some(exact_core_fetch::FAILURE_RECORDS),
        ..include!("../tests/fixtures/products/source.expr")
    });
}
