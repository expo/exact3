//! Closed-world bytecode optimizer at bake (LLP 1189, fuel schedule 8).
pub mod captures;
pub mod direct_calls;
pub mod fold;
pub mod fuse;
pub mod inline;
pub mod inline_oracle;
pub mod ir;
pub mod loop_hoist;
pub mod shapes;
pub mod sroa;
pub mod tdz_copy;

use exact_js_vm_api::bytecode::{BytecodeArtifact, Op};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptFlags {
    pub captures: bool,
    pub tdz: bool,
    pub cleanup: bool,
    pub closure_meta: bool,
    pub direct_calls: bool,
    pub inline: bool,
    pub sroa: bool,
    pub shapes: bool,
    pub fold: bool,
    pub fuse: bool,
    pub loop_hoist: bool,
}

impl OptFlags {
    pub const fn none() -> Self {
        Self {
            captures: false,
            tdz: false,
            cleanup: false,
            closure_meta: false,
            direct_calls: false,
            inline: false,
            sroa: false,
            shapes: false,
            fold: false,
            fuse: false,
            loop_hoist: false,
        }
    }

    pub const fn all() -> Self {
        Self {
            captures: true,
            tdz: true,
            cleanup: true,
            closure_meta: true,
            direct_calls: true,
            inline: true,
            sroa: true,
            shapes: true,
            fold: true,
            fuse: true,
            loop_hoist: true,
        }
    }

    /// Reads optional `EXACT_JS_OPT` comma-separated pass list for ablation measurements.
    /// Defaults to `OptFlags::all()` when unset or `"all"`.
    pub fn from_env() -> Self {
        let Ok(raw) = std::env::var("EXACT_JS_OPT") else {
            return Self::all();
        };
        let raw = raw.trim();
        if raw.is_empty() || raw == "all" {
            return Self::all();
        }
        if raw == "none" || raw == "0" {
            return Self::none();
        }
        let mut flags = Self::none();
        for tok in raw.split(',') {
            match tok.trim() {
                "captures" => flags.captures = true,
                "tdz" => flags.tdz = true,
                "cleanup" => flags.cleanup = true,
                "closure_meta" => flags.closure_meta = true,
                "direct_calls" => flags.direct_calls = true,
                "inline" => flags.inline = true,
                "sroa" => flags.sroa = true,
                "shapes" => flags.shapes = true,
                "fold" => flags.fold = true,
                "fuse" => flags.fuse = true,
                "loop_hoist" => flags.loop_hoist = true,
                _ => {}
            }
        }
        flags
    }
}

pub fn optimize(artifact: BytecodeArtifact, flags: OptFlags) -> BytecodeArtifact {
    if flags == OptFlags::none() {
        return artifact;
    }
    let mut prog = ir::decode_artifact(&artifact);
    if flags.captures {
        captures::run(&mut prog);
    }
    if flags.tdz {
        tdz_copy::eliminate_tdz(&mut prog);
    }
    if flags.closure_meta {
        direct_calls::fold_closure_meta(&mut prog);
    }
    if flags.cleanup {
        tdz_copy::cleanup(&mut prog);
    }
    if flags.direct_calls {
        direct_calls::run_direct_calls(&mut prog, !flags.inline);
        if flags.cleanup {
            tdz_copy::cleanup(&mut prog);
        }
    }
    if flags.inline {
        ir::split_alloc_temps(&mut prog);
        inline::run(&mut prog);
        if flags.captures {
            captures::run(&mut prog);
        }
        if flags.tdz {
            tdz_copy::eliminate_tdz(&mut prog);
        }
        if flags.direct_calls {
            direct_calls::run_direct_calls(&mut prog, true);
        }
        if flags.cleanup {
            tdz_copy::cleanup(&mut prog);
        }
    }
    if flags.shapes {
        shapes::run(&mut prog);
        if flags.cleanup {
            tdz_copy::cleanup(&mut prog);
        }
    }
    if flags.sroa {
        ir::split_alloc_temps(&mut prog);
        sroa::run(&mut prog);
        inline::fold_const_branches(&mut prog);
        if flags.cleanup {
            tdz_copy::cleanup(&mut prog);
        }
    }
    if flags.fold {
        fold::run(&mut prog);
        if flags.cleanup {
            tdz_copy::cleanup(&mut prog);
        }
    }
    if flags.fuse {
        fuse::run(&mut prog);
        if flags.cleanup {
            tdz_copy::cleanup(&mut prog);
        }
    }
    if flags.loop_hoist {
        loop_hoist::run(&mut prog);
    }
    if flags.cleanup {
        strip_dead_functions(&mut prog);
    }
    ir::encode_artifact(&prog)
}

/// Replaces unreachable non-exported functions (such as closures that were completely inlined
/// and removed by DCE) with a 2-instruction stub so they carry zero feedback sites.
fn strip_dead_functions(prog: &mut ir::OptProgram) {
    let n = prog.functions.len();
    let mut live = vec![false; n];
    let mut q = VecDeque::new();
    for (fi, f) in prog.functions.iter().enumerate() {
        if !f.name.is_empty() {
            live[fi] = true;
            q.push_back(fi);
        }
    }
    while let Some(fi) = q.pop_front() {
        for inst in &prog.functions[fi].code {
            let target = match inst.op {
                Op::NewClosure | Op::CallDirect | Op::GuardFunc => Some(inst.args[1] as usize),
                _ => None,
            };
            if let Some(t) = target {
                if t < n && !live[t] {
                    live[t] = true;
                    q.push_back(t);
                }
            }
        }
    }
    for (fi, f) in prog.functions.iter_mut().enumerate() {
        if !live[fi] {
            f.reg_count = 1;
            f.upvalues = 0;
            f.sites = 0;
            f.handlers.clear();
            f.meta = None;
            f.code = vec![
                ir::Inst::new(Op::LoadUndef, &[0]),
                ir::Inst::new(Op::Return, &[0]),
            ];
        }
    }
}
