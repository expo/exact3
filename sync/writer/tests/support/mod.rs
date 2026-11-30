mod authority;
mod busy_steps;
mod definite;
mod fixture;
mod maintenance;
mod measure;
mod recovery;
pub mod road;
mod store;

pub use fixture::*;
pub use store::*;

pub fn step<D: exact_store_api::StoreDirectory>(
    writer: &mut exact_sync_writer::Writer<'_, D, usize>,
    capability: usize,
    work: exact_sync_writer::Work,
) -> exact_sync_writer::Reply {
    writer.post(exact_sync_writer::Posted { capability, work });
    let answer = writer.step().unwrap();
    assert_eq!(answer.capability, capability);
    answer.reply
}

pub fn drive_active<D: exact_store_api::StoreDirectory>(
    writer: &mut exact_sync_writer::Writer<'_, D, usize>,
    capability: usize,
    work: exact_sync_writer::Work,
) -> exact_sync_writer::Reply {
    writer.post(exact_sync_writer::Posted { capability, work });
    let answer = loop {
        if let Some(answer) = writer.step() {
            break answer;
        }
        assert!(
            writer.active(),
            "expected an active call or a definite answer"
        );
    };
    assert_eq!(answer.capability, capability);
    answer.reply
}
