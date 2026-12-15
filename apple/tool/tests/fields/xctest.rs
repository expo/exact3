use exact_apple_tool::{simulator::Simulator, Result};

#[path = "../support/ui.rs"]
mod ui;

pub(super) fn run_field_xctest(device: &Simulator, test: &str) -> Result<()> {
    ui::run_xctest(device, test, include_str!("Burst.swift"))
}
