//! The staged-commit link check's seed (`tests/linking.rs`): Hello's product, whose
//! construction alone keeps one symbol of a staged commit alive. The check must refuse it.
#[allow(dead_code)]
mod core {
    include!("core_host.rs");
    pub fn kept() {
        run(Links::CORE);
        let kept: fn(&mut exact_kernel::Kernel) -> bool =
            exact_kernel::Kernel::abort_document_commit;
        std::hint::black_box(kept);
    }
}
fn main() {
    core::kept();
}
