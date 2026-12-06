fn compile_account_work(
    source: &str,
    controls: usize,
) -> (exact_plan::collection::CollectionPlan, Vec<u8>) {
    let thread = std::thread::current();
    let test = thread.name().unwrap().rsplit("::").next().unwrap();
    let app = std::env::temp_dir().join(format!(
        "contract-account-work-{}-{test}-{controls}",
        std::process::id()
    ));
    std::fs::create_dir(&app).unwrap();
    let entry = app.join("app.contract");
    std::fs::write(&entry, source).unwrap();
    std::fs::write(
        app.join("app.json"),
        include_str!("../../tests/fixtures/account/app.json"),
    )
    .unwrap();
    let compiled = contract::compile_path_collection_mapped(&entry);
    std::fs::remove_dir_all(app).unwrap();
    let compiled = compiled.unwrap();
    (compiled.plan, compiled.envelope)
}

#[path = "../../tests/account_work.rs"]
mod account;
