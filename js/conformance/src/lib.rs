//! Pinned 15-bundle SDK conformance matrix manifest and `ibex3` runner
//! (LLP 1208 D5, LLP 1210.003 D3).
#![forbid(unsafe_code)]

use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug, Deserialize)]
pub struct Matrix {
    pub platform: String,
    pub format: String,
    #[serde(default)]
    pub external: Vec<String>,
    pub bundle: Vec<BundleEntry>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BundleEntry {
    pub name: String,
    pub sha256: String,
    #[serde(default)]
    pub required_units: Option<u32>,
    #[serde(default)]
    pub eval_sites: Option<u32>,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub fixture: Option<String>,
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub host_replies: Vec<String>,
    #[serde(default)]
    pub refusals: Vec<String>,
}

pub fn load_matrix(path: &Path) -> Result<Matrix, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
}

pub fn compile_and_eval_ibex_json(source: &str) -> Result<String, String> {
    let opts = ibex_compile::CompileOptions {
        is_typescript: false,
        filename: "conformance.cjs".into(),
        return_module_namespace: false,
        ..ibex_compile::CompileOptions::default()
    };
    let wrapped = format!("console.log({source});");
    let bytes = ibex_compile::compile_source(&wrapped, &opts)
        .map_err(|e| format!("compile: {}", e.message))?;
    let mut vm = ibex_vm::Vm::new(ibex_vm::VmConfig {
        lockdown: true,
        allow_eval: false,
        ..ibex_vm::VmConfig::default()
    })
    .map_err(|e| format!("vm init: {e}"))?;
    let buf = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let sink = std::rc::Rc::clone(&buf);
    vm.print_sink = Some(Box::new(move |line: &str| {
        sink.borrow_mut().push_str(line);
    }));
    let _ = vm.run_module(bytes).map_err(|e| format!("run: {e}"))?;
    vm.drain_microtasks()
        .map_err(|e| format!("microtasks: {e}"))?;
    let out = buf.borrow().clone();
    Ok(out)
}
