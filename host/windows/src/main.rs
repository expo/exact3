//! Run a compiled Contract plan in a native window. This trial takes no compiler
//! dependency. Build the plan with contract build --target windows.
#[cfg(windows)]
mod win32;

#[cfg(windows)]
fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .filter(|_| args.next().is_none())
        .ok_or("usage: exact-windows <app.plan>")?;
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {path:?}: {e}"))?;
    let plan = exact_plan::Plan::decode(&bytes)
        .map_err(|e| format!("rebuild {path:?} with contract build --target windows: {e:?}"))?;
    win32::run(plan)
}

#[cfg(not(windows))]
fn main() -> Result<(), String> {
    Err("run exact-windows on Windows".into())
}
