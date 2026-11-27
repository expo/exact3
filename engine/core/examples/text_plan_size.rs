#![forbid(unsafe_code)]
#[path = "../tests/support/interim_plan.rs"]
mod interim_plan;
use core::hint::black_box;
use exact_core::CoreSession;
use interim_plan::INTERIM_TEXT_PLAN;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut session = CoreSession::new(1);
    if session.boot_plan(black_box(INTERIM_TEXT_PLAN)).is_err()
        || black_box(session.take_revision()).is_none()
    {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
