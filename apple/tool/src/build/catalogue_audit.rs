use super::*;

pub(super) fn check_compiler_inputs(
    output: &str,
    workspace: &Path,
    build: &Path,
    covers: impl Fn(&Path) -> bool,
) -> Result<()> {
    let messages: Vec<_> = cargo_messages(output).collect();
    let mut manifests = BTreeMap::new();
    let mut records = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for message in messages
        .iter()
        .filter(|m| m["reason"] == "compiler-artifact")
    {
        let id = text(message, "package_id")?;
        let manifest = Path::new(text(message, "manifest_path")?);
        let package = manifest
            .parent()
            .ok_or("Cargo manifest lacks its directory")?;
        manifests.insert(id, package);
        let source = normalize(Path::new(text(&message["target"], "src_path")?));
        let files = message["filenames"]
            .as_array()
            .filter(|files| !files.is_empty())
            .ok_or("Cargo artifact lacks its files")?;
        for file in files {
            let file = Path::new(file.as_str().ok_or("Cargo artifact has a non-path file")?);
            let record = dependency_record(file)?;
            if records.insert(record.clone()) {
                let data = read_record(&record, build)?;
                let mut files = dependencies(&data)?;
                let first = files
                    .next()
                    .ok_or("Cargo dependency record has no sources")?;
                let base = if first.is_absolute() || normalize(&workspace.join(&first)) == source {
                    workspace
                } else if normalize(&package.join(&first)) == source {
                    package
                } else {
                    return Err(
                        format!("cannot resolve compiler dependency {}", first.display()).into(),
                    );
                };
                for path in [first].into_iter().chain(files) {
                    paths.insert(base.join(path));
                }
            }
        }
    }
    if records.is_empty() {
        return Err("Cargo reported no compiler dependency records".into());
    }
    for message in messages
        .iter()
        .filter(|m| m["reason"] == "build-script-executed")
    {
        let package = manifests
            .get(text(message, "package_id")?)
            .ok_or("Cargo build script lacks its package manifest")?;
        let out_dir = Path::new(text(message, "out_dir")?);
        let run_stdout = out_dir.with_file_name("run").join("stdout");
        let record = if run_stdout.is_file() {
            run_stdout
        } else {
            out_dir.with_file_name("output")
        };
        if !records.insert(record.clone()) {
            continue;
        }
        let data = read_record(&record, build)?;
        check_build_environment(&data)?;
        for line in data.lines() {
            if let Some(path) = line
                .strip_prefix("cargo:rerun-if-changed=")
                .or_else(|| line.strip_prefix("cargo::rerun-if-changed="))
            {
                paths.insert(package.join(path));
            }
        }
    }
    #[cfg(debug_assertions)]
    if std::env::var_os("EXACT_TEST_CATALOGUE_AUDIT").is_some() {
        eprintln!(
            "Apple compiler audit: {} records, {} explicit paths",
            records.len(),
            paths.len()
        );
    }
    for path in paths {
        check_path(&path, build, &covers)?;
    }
    Ok(())
}

fn read_record(record: &Path, build: &Path) -> Result<String> {
    if !record
        .canonicalize()
        .is_ok_and(|path| path.starts_with(build))
    {
        return Err(format!(
            "Cargo record {} is missing or outside its build directory",
            record.display()
        )
        .into());
    }
    fs::read_to_string(record)
        .map_err(|error| format!("read Cargo record {}: {error}", record.display()).into())
}

pub(super) fn check_build_environment(data: &str) -> Result<()> {
    for line in data.lines() {
        if let Some(variable) = line
            .strip_prefix("cargo:rerun-if-env-changed=")
            .or_else(|| line.strip_prefix("cargo::rerun-if-env-changed="))
        {
            if !inputs::declared_build_environment(variable) {
                return Err(format!(
                    "build script observes undeclared environment variable {variable}"
                )
                .into());
            }
        }
    }
    Ok(())
}

fn text<'a>(message: &'a serde_json::Value, name: &str) -> Result<&'a str> {
    message[name]
        .as_str()
        .ok_or_else(|| format!("Cargo message lacks {name}").into())
}

fn dependency_record(file: &Path) -> Result<PathBuf> {
    let parent = file.parent().ok_or("Cargo artifact lacks its directory")?;
    if file.ends_with("build-script-build") {
        let hash = parent
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.rsplit_once('-'))
            .ok_or("Cargo build script lacks its unit hash")?
            .1;
        return Ok(parent.join(format!("build_script_build-{hash}.d")));
    }
    if parent.ends_with("deps") || parent.ends_with("out") {
        let stem = file
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("Cargo artifact lacks its name")?;
        return Ok(parent.join(format!("{}.d", stem.strip_prefix("lib").unwrap_or(stem))));
    }
    Ok(file.with_extension("d"))
}

fn dependencies(data: &str) -> Result<impl Iterator<Item = PathBuf> + '_> {
    let (_, sources) = data
        .lines()
        .next()
        .and_then(|line| line.split_once(": "))
        .ok_or("Cargo dependency record has no make rule")?;
    let mut bytes = sources.chars().peekable();
    Ok(std::iter::from_fn(move || {
        let mut path = String::new();
        while let Some(ch) = bytes.next() {
            match ch {
                '\\' if bytes.peek() == Some(&' ') => {
                    bytes.next();
                    path.push(' ');
                }
                ' ' if !path.is_empty() => break,
                ' ' => {}
                ch => path.push(ch),
            }
        }
        (!path.is_empty()).then(|| PathBuf::from(path))
    }))
}

pub(super) fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            _ => result.push(part),
        }
    }
    result
}

fn check_path(path: &Path, build: &Path, covers: &impl Fn(&Path) -> bool) -> Result<()> {
    let normalized = normalize(path);
    if path
        .components()
        .any(|part| part == std::path::Component::ParentDir)
        && fs::canonicalize(path).ok().as_ref() != Some(&normalized)
    {
        return Err(format!("Cargo read an unresolved input {}", path.display()).into());
    }
    if covers(&normalized)
        || (normalized.starts_with(build)
            && fs::canonicalize(&normalized).is_ok_and(|path| path.starts_with(build)))
    {
        return Ok(());
    }
    if normalized.is_dir()
        && !normalized
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_symlink())
    {
        let entries = normalized.read_dir().map_err(|error| {
            format!(
                "read Cargo input directory {}: {error}",
                normalized.display()
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("read Cargo input directory: {error}"))?;
            check_path(&entry.path(), build, covers)?;
        }
        return Ok(());
    }
    Err(format!("Cargo read unkeyed input {}", normalized.display()).into())
}
