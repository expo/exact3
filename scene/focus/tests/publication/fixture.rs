use exact_engine_api::host_seams::web_runtime::{WebDom as Kernel, WebRunner as Runner};

pub(super) fn boot(source: &str) -> Runner<()> {
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap()
}

pub(super) fn id(kernel: &Kernel, test: &str) -> u32 {
    kernel
        .node_by_key(kernel.find_first_by_test_id(test).unwrap_or_else(|| panic!("{test}")))
        .unwrap()
        .id
}
