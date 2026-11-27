use super::*;
use exact_js_syntax::Mode;
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn module<R: Candidate>(src: &str, mode: Mode, l: Limits) -> Check<R> {
    let js = if mode == Mode::TypeScript {
        let mut child=Command::new("bun").args(["-e","console.log(new Bun.Transpiler({loader:'ts'}).transformSync(await Bun.stdin.text()))"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e|e.to_string())?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(src.as_bytes())
            .map_err(|e| e.to_string())?;
        let output = child.wait_with_output().map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err("TypeScript transpilation failed".into());
        }
        String::from_utf8(output.stdout).map_err(|e| e.to_string())?
    } else {
        src.into()
    };
    R::bounded(R::bake(&js)?, l)
}

struct Bridge;
impl Bridge {
    fn register_shape<R: Candidate>(r: &mut R, sh: &Shape) -> Check<()> {
        r.register(sh)
    }
}
include!(concat!(env!("OUT_DIR"), "/shared_cases.rs"));
