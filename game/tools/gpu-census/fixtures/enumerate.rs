mod bound;
mod frame;
mod options;
use exact_game_render_core::{Producer, Renderer};

struct Census(std::path::PathBuf);
impl Census {
    fn register(&mut self, case: &str, add: impl FnOnce(&mut Renderer), linear: bool, pixel: bool) {
        let mut r = Renderer::new(Default::default(), 1, 1);
        r.record_selections().unwrap();
        add(&mut r);
        frame::record(&self.0, case, &mut r, linear, pixel);
    }
    fn producer(&mut self, case: &str, p: impl Producer) {
        self.register(case, |r| r.add(p), false, false);
    }
}

/// Whether the engine accepts what `f` registers: a refusal is a panic naming its fix.
pub fn accepts(f: impl FnOnce() + std::panic::UnwindSafe) -> bool {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let accepted = std::panic::catch_unwind(f).is_ok();
    std::panic::set_hook(hook);
    accepted
}

/// The text a producer registers, for checks that an argument is data.
pub fn text(p: impl Producer) -> String {
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(p);
    let mut shaders = r.shaders();
    assert_eq!(shaders.len(), 1);
    shaders.pop().unwrap().text
}

fn main() {
    let mut c = Census(std::env::args_os().nth(1).unwrap().into());
    options::enumerate(&mut c);
    c.register(
        "drift",
        |r| {
            r.add(exact_game_drift::sprites());
            r.add(exact_game_drift::meshes());
        },
        false,
        false,
    );
    c.producer("compare-cubes", exact_game_compare::frame::cube(1.));
}
