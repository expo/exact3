//! Bundle-time literals without a global process shim (LLP 1209.001 D1).
use crate::{BuildError, BuildMode};
use std::collections::BTreeMap;

/// Explicit public configuration embedded in the bundle. Never supply secrets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublicEnv(BTreeMap<String, String>);

impl PublicEnv {
    pub fn new() -> Self {
        Self::default()
    }

    /// Accept an ASCII identifier of at most 128 bytes and a value of at most
    /// 4,096 bytes. Reserved keys cannot override the mode or introduce a shim.
    pub fn insert(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), BuildError> {
        let key = key.into();
        let value = value.into();
        let first = |b: u8| b.is_ascii_alphabetic() || b == b'_';
        if key.len() > 128
            || !key.bytes().next().is_some_and(first)
            || !key.bytes().all(|b| first(b) || b.is_ascii_digit())
            || matches!(key.as_str(), "NODE_ENV" | "process")
        {
            return Err(BuildError::new(
                "contract-ts-public-env",
                "use a public environment key matching [A-Za-z_][A-Za-z0-9_]*, at most 128 bytes; NODE_ENV and process are reserved",
            ));
        }
        if value.len() > 4096 {
            return Err(BuildError::new(
                "contract-ts-public-env",
                "reduce the public environment value to at most 4096 bytes",
            ));
        }
        self.0.insert(key, value);
        Ok(())
    }

    pub fn try_from_pairs<K: Into<String>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (K, V)>,
    ) -> Result<Self, BuildError> {
        let mut env = Self::new();
        for (key, value) in pairs {
            env.insert(key, value)?;
        }
        Ok(env)
    }

    /// Declared public keys in sorted order, excluding the built-in NODE_ENV.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

/// Replace only environment property reads, preserving `typeof process` probes.
pub fn define_args(mode: BuildMode, public_env: &PublicEnv) -> Vec<String> {
    let mode = match mode {
        BuildMode::Release => "production",
        BuildMode::Development { .. } => "development",
    };
    let public = public_env.0.iter().map(|(k, v)| (k.as_str(), v.as_str()));
    std::iter::once(("NODE_ENV", mode))
        .chain(public)
        .map(|(key, value)| {
            let literal = serde_json::to_string(value).expect("strings serialize as JSON literals");
            format!("--define:process.env.{key}={literal}")
        })
        .collect()
}
