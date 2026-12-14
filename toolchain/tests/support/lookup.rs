//! A staged command that looks up its argument on the PATH the bootstrap supplied.
use exact_toolchain::{component_entry, Component, TARGET};
use std::{fs, path::Path};

pub fn core_entry() -> &'static str {
    component_entry(Component::Core, TARGET)
}

pub fn core_name() -> &'static str {
    core_entry().strip_prefix("bin/").unwrap()
}

pub fn stage(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, b"#!/bin/sh\ncommand -v \"$1\"\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let system = std::env::var_os("SystemRoot").expect("Windows system directory");
        fs::copy(Path::new(&system).join("System32/where.exe"), path).unwrap();
    }
}
