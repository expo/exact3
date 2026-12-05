use std::path::Path;

mod activity;
mod build;
mod ledger;
pub mod modules;
mod sdk;
mod verify;

pub use activity::{render_main_activity, render_manifest};
pub use build::{build_from_prebuilt_pack, stage_prebuilt_pack};

const MIN_SDK: u32 = 31;
const TARGET_SDK: u32 = 36;
const PAGE: u64 = 16384;
const LIBRARY: &str = "lib/arm64-v8a/libhello_android.so";
const PLAN: &str = "assets/hello.plan";

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug)]
pub enum Product {
    Hello,
    Reference,
}

impl Product {
    pub fn package(self) -> &'static str {
        match self {
            Self::Hello => "com.exact.hello",
            Self::Reference => "com.exact.android.reference",
        }
    }

    pub fn apk_name(self) -> &'static str {
        match self {
            Self::Hello => "hello.apk",
            Self::Reference => "reference.apk",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sizes {
    pub apk: u64,
    pub library: u64,
    pub dex: u64,
    pub resources: u64,
    pub plan: u64,
    pub signature: u64,
    pub zip_overhead: u64,
}

pub fn preflight() -> Result<()> {
    sdk::Sdk::resolve(&workspace()?).map(|_| ())
}

pub fn build(product: Product, directory: &Path) -> Result<Sizes> {
    build::build(product, directory)
}

fn workspace() -> Result<std::path::PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .map_err(|error| format!("resolve Android tool workspace: {error}"))
}

impl Sizes {
    fn parts(self) -> [(&'static str, u64); 7] {
        [
            ("apk", self.apk),
            ("library", self.library),
            ("dex", self.dex),
            ("resources", self.resources),
            ("plan", self.plan),
            ("signature", self.signature),
            ("zip_overhead", self.zip_overhead),
        ]
    }

    fn check(self, ceiling: Self) -> Result<()> {
        let failures: Vec<_> = self
            .parts()
            .into_iter()
            .zip(ceiling.parts())
            .filter(|((_, actual), (_, limit))| actual > limit)
            .map(|((name, actual), (_, limit))| {
                format!("{name} exceeds its ledger ceiling ({actual} > {limit} B)")
            })
            .collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "{}; inspect android/ledger.toml",
                failures.join(", ")
            ))
        }
    }
}

#[cfg(test)]
mod applier_tests;
#[cfg(test)]
mod modules_tests;
#[cfg(test)]
mod sdk_tests;
#[cfg(test)]
mod tests;
