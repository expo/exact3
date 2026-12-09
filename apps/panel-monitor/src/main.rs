//! `panel-monitor`: the System Monitor on a Wayland display, as the Flipper One's system
//! interface hosts an app. `panel-monitor --frame FILE` writes its first frame as a PPM
//! image and exits, on any machine.

use exact_linux::Host;
use panel_monitor::flipper::PANEL;
use panel_monitor::{History, Machine, PLAN};
use std::cell::RefCell;
use std::rc::Rc;

fn main() -> Result<(), String> {
    let plan =
        exact_plan::Plan::decode(PLAN).map_err(|e| format!("panel.plan does not decode: {e:?}"))?;
    let history = Rc::new(RefCell::new(History::default()));
    let machine = Machine {
        root: "/".into(),
        history: history.clone(),
    };
    let mut host: Host<Machine> = Host::boot(plan, "/", machine, (), PANEL)?;
    host.pictures_with(Box::new(move |source| history.borrow_mut().picture(source)));
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() == Some("--frame") {
        let file = arguments.next().ok_or("--frame needs the file to write")?;
        return std::fs::write(&file, host.frame()?.ppm()).map_err(|e| format!("{file}: {e}"));
    }
    #[cfg(target_os = "linux")]
    {
        panel_monitor::flipper::on_the_panel(&mut host);
        exact_linux::wayland::run(&mut host, "panel-monitor")?;
    }
    #[cfg(not(target_os = "linux"))]
    return Err("a display needs Linux and Wayland; on this machine use --frame FILE".into());
    #[cfg(target_os = "linux")]
    Ok(())
}
