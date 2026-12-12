//! App-owned Android Kotlin native view discovery and confined staging (`modules/android/*.kt`,
//! `LLP 1024`). Confines every discovered source file inside `app_dir/modules/android/`, opens
//! every component via `openat(..., O_NOFOLLOW)` on Unix to prevent intermediate-directory
//! TOCTOU, rejects reserved host/platform packages, validates all sources before touching
//! `out_dir`, emits the isolated Kotlin module entry (`exact.android.app.GeneratedExactModuleEntry`),
//! and never links native-view sources into apps declaring no `NativeView` nodes (`P9`, `P12`, `P13`).

use crate::Result;
use std::collections::HashSet;
use std::fs::{self, File};
#[cfg(not(unix))]
use std::io::ErrorKind;
#[cfg(unix)]
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const RESERVED_PACKAGE_PREFIXES: [&str; 13] = [
    "exact",
    "dev.exact",
    "android",
    "androidx",
    "com.android",
    "dalvik",
    "kotlin",
    "java",
    "javax",
    "org.json",
    "org.w3c",
    "org.xml",
    "org.apache.http",
];

const KOTLIN_HARD_KEYWORDS: [&str; 28] = [
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "false",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "true",
    "try",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
    "while",
];

fn format_kotlin_package_ref(pkg: &str) -> String {
    pkg.split('.')
        .map(|seg| {
            if KOTLIN_HARD_KEYWORDS.contains(&seg) {
                format!("`{seg}`")
            } else {
                seg.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// Discover and read confined `modules/android/*.kt` files relative to a single pinned `app_dir`
/// directory descriptor on Unix (`openat(..., O_NOFOLLOW | O_NONBLOCK)` throughout, zero reopen
/// TOCTOU). Returns sorted `(relative_path, utf8_source)` pairs, or `None` when `modules/android`
/// does not exist.
#[cfg(unix)]
fn load_confined_kotlin_sources(app_dir: &Path) -> Result<Option<Vec<(PathBuf, String)>>> {
    use std::ffi::{CStr, CString, OsStr};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    fn clear_errno() {
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        // SAFETY: thread-local errno pointer is always valid on the current thread.
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        // SAFETY: thread-local errno pointer is always valid on the current thread.
        unsafe {
            *libc::__errno_location() = 0;
        }
    }

    struct DirGuard(*mut libc::DIR);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` came from a successful `libc::fdopendir`.
                unsafe { libc::closedir(self.0) };
            }
        }
    }

    fn open_dir_nofollow(parent: &OwnedFd, name: &str, label: &str) -> Result<Option<OwnedFd>> {
        let name_c = CString::new(name).map_err(|_| format!("invalid component {label}"))?;
        // SAFETY: `parent` is a valid open directory fd and `name_c` is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name_c.as_ptr(),
                libc::O_RDONLY
                    | libc::O_DIRECTORY
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            let err = std::io::Error::last_os_error();
            return match err.raw_os_error() {
                Some(libc::ENOENT) => Ok(None),
                Some(libc::ELOOP | libc::ENOTDIR) => Err(format!(
                    "{label} must be a non-symlink directory (escapes the app directory)"
                )),
                _ => Err(format!("cannot open {label}: {err}")),
            };
        }
        // SAFETY: `fd >= 0` is a uniquely owned file descriptor.
        Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn walk_dir_fd(
        dir_fd: OwnedFd,
        rel_dir: &Path,
        visited: &mut HashSet<(u64, u64)>,
        out: &mut Vec<(PathBuf, String)>,
    ) -> Result<()> {
        // SAFETY: `dir_fd` is a valid open directory fd; duplicate for `fdopendir` so `openat`
        // can still use `dir_fd` safely while `DirGuard` owns the `DIR*` stream.
        let dup_fd = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup_fd < 0 {
            return Err(format!(
                "cannot duplicate directory fd for modules/android/{}: {}",
                rel_dir.display(),
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: `dup_fd` is a valid owned directory fd transferred to `fdopendir`.
        let dir_ptr = unsafe { libc::fdopendir(dup_fd) };
        if dir_ptr.is_null() {
            let err = std::io::Error::last_os_error();
            // SAFETY: `dup_fd` is owned here; `fdopendir` failed, so nothing else will close it.
            unsafe { libc::close(dup_fd) };
            return Err(format!(
                "cannot read modules/android/{}: {err}",
                rel_dir.display()
            ));
        }
        let guard = DirGuard(dir_ptr);
        let mut names: Vec<CString> = Vec::new();
        loop {
            clear_errno();
            // SAFETY: `guard.0` is a valid `DIR*`.
            let entry = unsafe { libc::readdir(guard.0) };
            if entry.is_null() {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error().unwrap_or(0) != 0 {
                    return Err(format!(
                        "error enumerating modules/android/{}: {err}",
                        rel_dir.display()
                    ));
                }
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated C string inside the `dirent`.
            let c_name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let bytes = c_name.to_bytes();
            if bytes == b"." || bytes == b".." || bytes.starts_with(b".") {
                continue;
            }
            names.push(c_name.to_owned());
        }
        drop(guard);

        for c_name in names {
            let os_name = OsStr::from_bytes(c_name.as_bytes());
            let rel_child = rel_dir.join(os_name);
            validate_safe_path(&rel_child)?;
            // SAFETY: `dir_fd` is a pinned open directory fd and `c_name` is NUL-terminated.
            let child_fd = unsafe {
                libc::openat(
                    dir_fd.as_raw_fd(),
                    c_name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            };
            if child_fd < 0 {
                let err = std::io::Error::last_os_error();
                return match err.raw_os_error() {
                    Some(libc::ELOOP) => Err(format!(
                        "modules/android file {} cannot resolve symlink and escapes modules/android",
                        rel_child.display()
                    )),
                    _ => Err(format!(
                        "cannot open confined modules/android/{}: {err}",
                        rel_child.display()
                    )),
                };
            }
            // SAFETY: `child_fd` is a valid uniquely owned file descriptor.
            let owned = unsafe { OwnedFd::from_raw_fd(child_fd) };
            let file = File::from(owned);
            let meta = file.metadata().map_err(|e| {
                format!("cannot fstat modules/android/{}: {e}", rel_child.display())
            })?;
            if meta.is_dir() {
                let key = (meta.dev(), meta.ino());
                if visited.insert(key) {
                    walk_dir_fd(OwnedFd::from(file), &rel_child, visited, out)?;
                }
            } else if meta.is_file() {
                if rel_child.extension().is_some_and(|e| e == "kt") {
                    let mut file = file;
                    let mut raw = Vec::new();
                    file.read_to_end(&mut raw).map_err(|e| {
                        format!("cannot read modules/android/{}: {e}", rel_child.display())
                    })?;
                    let src = String::from_utf8(raw).map_err(|_| {
                        format!(
                            "modules/android file {} is not valid UTF-8",
                            rel_child.display()
                        )
                    })?;
                    out.push((rel_child, src));
                }
            } else {
                return Err(format!(
                    "modules/android/{} must be a regular file or directory",
                    rel_child.display()
                ));
            }
        }
        Ok(())
    }

    let app_canon = app_dir
        .canonicalize()
        .map_err(|e| format!("cannot canonicalize app dir {}: {e}", app_dir.display()))?;
    let app_c = CString::new(app_canon.as_os_str().as_bytes())
        .map_err(|_| format!("invalid app dir {}", app_dir.display()))?;
    // SAFETY: `app_c` is NUL-terminated; returned fd is wrapped in `OwnedFd`.
    let raw_app_fd = unsafe {
        libc::open(
            app_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if raw_app_fd < 0 {
        return Err(format!(
            "cannot open app dir {}: {}",
            app_dir.display(),
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: `raw_app_fd >= 0` is uniquely owned.
    let app_fd = unsafe { OwnedFd::from_raw_fd(raw_app_fd) };
    let Some(modules_fd) = open_dir_nofollow(&app_fd, "modules", "modules/")? else {
        return Ok(None);
    };
    let Some(android_fd) = open_dir_nofollow(&modules_fd, "android", "modules/android")? else {
        return Ok(None);
    };
    let mut visited = HashSet::new();
    // SAFETY: `android_fd` is an open directory descriptor; `F_DUPFD_CLOEXEC` returns a fresh
    // uniquely owned descriptor (`d >= 0`) passed directly into `OwnedFd::from_raw_fd`.
    let android_meta = File::from(unsafe {
        let d = libc::fcntl(android_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
        if d < 0 {
            return Err(format!(
                "cannot stat modules/android: {}",
                std::io::Error::last_os_error()
            ));
        }
        OwnedFd::from_raw_fd(d)
    })
    .metadata()
    .map_err(|e| format!("cannot stat modules/android: {e}"))?;
    visited.insert((android_meta.dev(), android_meta.ino()));
    let mut out = Vec::new();
    walk_dir_fd(android_fd, Path::new(""), &mut visited, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Some(out))
}

#[cfg(not(unix))]
fn load_confined_kotlin_sources(app_dir: &Path) -> Result<Option<Vec<(PathBuf, String)>>> {
    let app_canon = app_dir
        .canonicalize()
        .map_err(|e| format!("cannot canonicalize app dir {}: {e}", app_dir.display()))?;
    let modules_parent = app_dir.join("modules");
    match fs::symlink_metadata(&modules_parent) {
        Ok(m) if !m.file_type().is_dir() => {
            return Err("modules/ is a symlink and escapes the app directory".into());
        }
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot stat modules/: {e}")),
    }
    let mod_dir = modules_parent.join("android");
    match fs::symlink_metadata(&mod_dir) {
        Ok(m) if !m.file_type().is_dir() => {
            return Err("modules/android is a symlink and escapes the app directory".into());
        }
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot stat modules/android: {e}")),
    }
    let base = mod_dir
        .canonicalize()
        .map_err(|e| format!("cannot open modules/android: {e}"))?;
    if !base.starts_with(&app_canon) {
        return Err("modules/android escapes the app directory".into());
    }
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(base.clone());
    let mut paths = Vec::new();
    walk_kotlin_non_unix(&base, &base, &mut visited_dirs, &mut paths)?;
    paths.sort();
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        let rel = p
            .strip_prefix(&base)
            .map_err(|_| format!("{} escapes modules/android", p.display()))?
            .to_path_buf();
        let src = fs::read_to_string(&p)
            .map_err(|e| format!("cannot read UTF-8 Kotlin source {}: {e}", p.display()))?;
        out.push((rel, src));
    }
    Ok(Some(out))
}

#[cfg(not(unix))]
fn walk_kotlin_non_unix(
    base: &Path,
    dir: &Path,
    visited_dirs: &mut HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) -> Result<()> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| format!("cannot read directory entry: {e}"))?;
    for entry in entries {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        validate_safe_path(&path)?;
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "modules/android file {} cannot resolve symlink and escapes modules/android",
                path.display()
            ));
        }
        let canon = path
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
        if !canon.starts_with(base) {
            return Err(format!(
                "modules/android file {} escapes modules/android",
                path.display()
            ));
        }
        if meta.is_dir() {
            if visited_dirs.insert(canon.clone()) {
                walk_kotlin_non_unix(base, &canon, visited_dirs, out)?;
            }
        } else if meta.is_file() && canon.extension().is_some_and(|e| e == "kt") {
            out.push(canon);
        }
    }
    Ok(())
}

/// Return sorted relative paths under `modules/android/` confined inside `app_dir`.
#[cfg(test)]
pub(crate) fn discover_kotlin_sources(app_dir: &Path) -> Result<Vec<PathBuf>> {
    let Some(files) = load_confined_kotlin_sources(app_dir)? else {
        return Ok(Vec::new());
    };
    Ok(files
        .into_iter()
        .map(|(rel, _)| Path::new("modules/android").join(rel))
        .collect())
}

fn validate_safe_path(path: &Path) -> Result<&str> {
    let Some(text) = path.to_str() else {
        return Err(format!(
            "modules/android path {} is not valid UTF-8",
            path.display()
        ));
    };
    if text.bytes().any(|b| b == b'\n' || b == b'\r' || b == 0) {
        return Err(format!(
            "modules/android path {:?} contains control characters",
            text
        ));
    }
    Ok(text)
}

/// Discover and validate app-owned Android native view Kotlin sources for `plan`.
/// Returns `(native_views_enabled, kotlin_sources)`.
#[cfg(test)]
pub(crate) fn select_android_native_views(
    plan: &exact_plan::Plan,
    app_dir: &Path,
) -> Result<(bool, Vec<PathBuf>)> {
    if !exact_core_link::plan_uses_native_views(plan) {
        return Ok((false, Vec::new()));
    }
    let kt_files = discover_kotlin_sources(app_dir)?;
    if kt_files.is_empty() {
        return Err(
            "app places a native view tag on Android, but no `modules/android/*.kt` implementation was found (define `ExactModule` and `fun exactModule(context: ExactModuleContext): ExactModule`)"
                .into(),
        );
    }
    Ok((true, kt_files))
}

/// Normalize BOM and Kotlin line endings (`\r\n`, `\r` -> `\n`), then strip Kotlin `//` line
/// comments, nested `/* ... */` block comments, and string/char literals (including recursive
/// `${ ... }` string template expressions and raw strings ending in 4+ quotes), preserving
/// newlines and replacing stripped content with spaces.
fn strip_kotlin_comments_and_strings(src: &str) -> String {
    let normalized = src
        .replace('\u{FEFF}', " ")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let bytes = normalized.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    strip_code_region(bytes, &mut i, &mut out, false);
    String::from_utf8(out).unwrap_or_default()
}

fn push_space_or_nl(out: &mut Vec<u8>, b: u8) {
    out.push(if b == b'\n' { b'\n' } else { b' ' });
}

/// Scan Kotlin code until EOF or (when `stop_on_rbrace` is true) the matching `}` of a `${...}`
/// string template expression. When `stop_on_rbrace` is true, everything scanned (including inner
/// braces) is emitted as spaces/newlines so template code never disturbs top-level brace depth.
fn strip_code_region(bytes: &[u8], i: &mut usize, out: &mut Vec<u8>, stop_on_rbrace: bool) {
    let n = bytes.len();
    let mut brace_depth = 0usize;
    while *i < n {
        if *i + 1 < n && bytes[*i] == b'/' && bytes[*i + 1] == b'/' {
            out.extend_from_slice(b"  ");
            *i += 2;
            while *i < n && bytes[*i] != b'\n' {
                out.push(b' ');
                *i += 1;
            }
        } else if *i + 1 < n && bytes[*i] == b'/' && bytes[*i + 1] == b'*' {
            let mut depth = 1usize;
            out.extend_from_slice(b"  ");
            *i += 2;
            while *i < n && depth > 0 {
                if *i + 1 < n && bytes[*i] == b'/' && bytes[*i + 1] == b'*' {
                    depth += 1;
                    out.extend_from_slice(b"  ");
                    *i += 2;
                } else if *i + 1 < n && bytes[*i] == b'*' && bytes[*i + 1] == b'/' {
                    depth -= 1;
                    out.extend_from_slice(b"  ");
                    *i += 2;
                } else {
                    push_space_or_nl(out, bytes[*i]);
                    *i += 1;
                }
            }
        } else if *i + 2 < n && bytes[*i] == b'"' && bytes[*i + 1] == b'"' && bytes[*i + 2] == b'"'
        {
            let mut d = *i;
            while d > 0 && bytes[d - 1] == b'$' {
                d -= 1;
            }
            let dollar_prefix = (*i - d).max(1);
            out.extend_from_slice(b"   ");
            *i += 3;
            while *i < n {
                if bytes[*i] == b'"' {
                    let start = *i;
                    while *i < n && bytes[*i] == b'"' {
                        out.push(b' ');
                        *i += 1;
                    }
                    if *i - start >= 3 {
                        break;
                    }
                } else if bytes[*i] == b'$' {
                    let ds = *i;
                    while *i < n && bytes[*i] == b'$' {
                        out.push(b' ');
                        *i += 1;
                    }
                    if *i - ds >= dollar_prefix && *i < n && bytes[*i] == b'{' {
                        out.push(b' ');
                        *i += 1;
                        strip_code_region(bytes, i, out, true);
                    }
                } else {
                    push_space_or_nl(out, bytes[*i]);
                    *i += 1;
                }
            }
        } else if bytes[*i] == b'"' {
            let mut d = *i;
            while d > 0 && bytes[d - 1] == b'$' {
                d -= 1;
            }
            let dollar_prefix = (*i - d).max(1);
            out.push(b' ');
            *i += 1;
            while *i < n {
                let c = bytes[*i];
                if c == b'\\' && *i + 1 < n {
                    out.push(b' ');
                    push_space_or_nl(out, bytes[*i + 1]);
                    *i += 2;
                    continue;
                }
                if c == b'$' {
                    let ds = *i;
                    while *i < n && bytes[*i] == b'$' {
                        out.push(b' ');
                        *i += 1;
                    }
                    if *i - ds >= dollar_prefix && *i < n && bytes[*i] == b'{' {
                        out.push(b' ');
                        *i += 1;
                        strip_code_region(bytes, i, out, true);
                    }
                    continue;
                }
                push_space_or_nl(out, c);
                *i += 1;
                if c == b'"' {
                    break;
                }
            }
        } else if bytes[*i] == b'\'' {
            out.push(b' ');
            *i += 1;
            while *i < n {
                let c = bytes[*i];
                if c == b'\\' && *i + 1 < n {
                    out.push(b' ');
                    push_space_or_nl(out, bytes[*i + 1]);
                    *i += 2;
                    continue;
                }
                push_space_or_nl(out, c);
                *i += 1;
                if c == b'\'' {
                    break;
                }
            }
        } else if bytes[*i] == b'`' {
            // Backtick-quoted Kotlin identifiers (`[^`\r\n]+`) may contain `'`, `"`, `//`, `/*`,
            // `{`, or `}` without starting literals, comments, or blocks. Preserve them verbatim at
            // top level so `package `exact`.android` stays visible to `extract_package_name`.
            if stop_on_rbrace {
                out.push(b' ');
            } else {
                out.push(b'`');
            }
            *i += 1;
            while *i < n {
                let c = bytes[*i];
                if stop_on_rbrace {
                    push_space_or_nl(out, c);
                } else {
                    out.push(c);
                }
                *i += 1;
                if c == b'`' || c == b'\n' {
                    break;
                }
            }
        } else if stop_on_rbrace {
            let c = bytes[*i];
            push_space_or_nl(out, c);
            *i += 1;
            if c == b'{' {
                brace_depth += 1;
            } else if c == b'}' {
                if brace_depth == 0 {
                    return;
                }
                brace_depth -= 1;
            }
        } else {
            out.push(bytes[*i]);
            *i += 1;
        }
    }
}

fn is_plain_kotlin_segment(seg: &str) -> bool {
    let mut chars = seg.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_alphabetic() || first == '_') && chars.all(|c| c.is_alphanumeric() || c == '_')
}

fn is_reserved_package(pkg: &str) -> bool {
    RESERVED_PACKAGE_PREFIXES.iter().any(|prefix| {
        pkg == *prefix || pkg.strip_prefix(prefix).is_some_and(|r| r.starts_with('.'))
    })
}

fn parse_kotlin_package_segments(s: &str, start: usize) -> Result<(String, usize)> {
    let bytes = s.as_bytes();
    let mut i = start;
    let skip_ws = |idx: &mut usize| {
        while let Some(ch) = s[*idx..].chars().next() {
            if ch.is_whitespace() {
                *idx += ch.len_utf8();
            } else {
                break;
            }
        }
    };
    skip_ws(&mut i);
    let mut segments: Vec<String> = Vec::new();
    loop {
        if i >= bytes.len() {
            return Err("malformed `package` declaration: unexpected end of file".into());
        }
        let seg = if bytes[i] == b'`' {
            i += 1;
            let seg_start = i;
            while i < bytes.len() && bytes[i] != b'`' && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            if i >= bytes.len() || bytes[i] != b'`' || i == seg_start {
                return Err("malformed backtick-quoted segment in `package` declaration".into());
            }
            let raw = &s[seg_start..i];
            i += 1;
            raw
        } else {
            let seg_start = i;
            let mut chars = s[i..].char_indices();
            match chars.next() {
                Some((_, first)) if first.is_alphabetic() || first == '_' => {
                    i += first.len_utf8();
                }
                _ => {
                    return Err("malformed `package` declaration: expected identifier".into());
                }
            }
            for (_, ch) in chars {
                if ch.is_alphanumeric() || ch == '_' {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            &s[seg_start..i]
        };
        if !is_plain_kotlin_segment(seg) {
            return Err(format!("unsupported Kotlin package segment `{seg}`"));
        }
        segments.push(seg.to_owned());
        let mut probe = i;
        skip_ws(&mut probe);
        if probe < bytes.len() && bytes[probe] == b'.' {
            i = probe + 1;
            skip_ws(&mut i);
            continue;
        }
        break;
    }
    Ok((segments.join("."), i))
}

/// Extract the Kotlin `package` header at brace depth 0 from comment/string-stripped source.
/// Handles BOM, CR/LF line endings, Unicode whitespace, `@file:` annotations, whitespace around
/// `.`, `;` without space, and backtick-quoted segments; fails closed (`Err`) on malformed or
/// duplicate `package` headers.
fn extract_package_name(stripped: &str) -> Result<Option<String>> {
    let bytes = stripped.as_bytes();
    let mut depth = 0usize;
    let mut in_backtick = false;
    let mut i = 0usize;
    let mut found: Option<String> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if in_backtick {
            if b == b'`' || b == b'\n' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'`' => {
                in_backtick = true;
                i += 1;
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'p' if depth == 0 && stripped[i..].starts_with("package") => {
                let before_ok = stripped[..i]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'));
                let after = i + "package".len();
                let after_ok = stripped[after..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || c == '`');
                if before_ok && after_ok {
                    if found.is_some() {
                        return Err("duplicate `package` declaration in Kotlin source".into());
                    }
                    let (pkg, next_i) = parse_kotlin_package_segments(stripped, after)?;
                    found = Some(pkg);
                    i = next_i;
                    continue;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    Ok(found)
}

/// Detect a top-level `fun exactModule(` declaration (brace depth 0) in comment/string-stripped Kotlin.
fn declares_top_level_exact_module(stripped: &str) -> bool {
    let bytes = stripped.as_bytes();
    let mut depth = 0usize;
    let mut in_backtick = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_backtick {
            if b == b'`' || b == b'\n' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'`' => {
                in_backtick = true;
                i += 1;
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'f' if depth == 0 && stripped[i..].starts_with("fun") => {
                let before_ok = stripped[..i]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                let after_fun = i + 3;
                let ws_ok = stripped[after_fun..]
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace);
                if before_ok && ws_ok {
                    let rest = stripped[after_fun..].trim_start();
                    if let Some(after_name) = rest.strip_prefix("exactModule") {
                        if after_name.trim_start().starts_with('(') {
                            return true;
                        }
                    }
                }
                i += 3;
            }
            _ => i += 1,
        }
    }
    false
}

fn resolve_for_overlap(path: &Path) -> Result<PathBuf> {
    let abs = std::path::absolute(path)
        .map_err(|e| format!("cannot resolve staging dir {}: {e}", path.display()))?;
    let mut resolved = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => resolved.push(p.as_os_str()),
            Component::RootDir => resolved.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if resolved.exists() {
                    resolved = resolved
                        .canonicalize()
                        .map_err(|e| format!("cannot canonicalize {}: {e}", resolved.display()))?;
                }
                resolved.pop();
            }
            Component::Normal(seg) => {
                resolved.push(seg);
                if resolved.exists() {
                    resolved = resolved
                        .canonicalize()
                        .map_err(|e| format!("cannot canonicalize {}: {e}", resolved.display()))?;
                }
            }
        }
    }
    Ok(resolved)
}

/// Confine, read through `openat(..., O_NOFOLLOW)` handles, validate packages and `exactModule`
/// entry point BEFORE touching `out_dir`, and stage all `modules/android/*.kt` files for `plan`
/// into `out_dir` as pure ASCII `nv_0000.kt`, ..., plus `nv_entry.kt`.
/// Returns the number of app Kotlin files staged (`0` for non-native-view plans per `P9`).
pub fn stage_android_native_views(
    plan: &exact_plan::Plan,
    app_dir: &Path,
    out_dir: &Path,
) -> Result<usize> {
    if !exact_core_link::plan_uses_native_views(plan) {
        return Ok(0);
    }
    let app_canon = app_dir
        .canonicalize()
        .map_err(|e| format!("cannot canonicalize app dir {}: {e}", app_dir.display()))?;
    let out_check = resolve_for_overlap(out_dir)?;
    if out_check.starts_with(&app_canon) || app_canon.starts_with(&out_check) {
        return Err(format!(
            "staging directory {} must not overlap app directory {}",
            out_dir.display(),
            app_dir.display()
        ));
    }

    let Some(loaded) = load_confined_kotlin_sources(app_dir)? else {
        return Err(
            "app places a native view tag on Android, but no `modules/android/*.kt` implementation was found (define `ExactModule` and `fun exactModule(context: ExactModuleContext): ExactModule`)"
                .into(),
        );
    };
    if loaded.is_empty() {
        return Err(
            "app places a native view tag on Android, but no `modules/android/*.kt` implementation was found (define `ExactModule` and `fun exactModule(context: ExactModuleContext): ExactModule`)"
                .into(),
        );
    }

    // Validate every confined source in memory before touching `out_dir`.
    let mut staged_sources: Vec<String> = Vec::with_capacity(loaded.len());
    let mut entry_packages: Vec<(PathBuf, Option<String>)> = Vec::new();
    for (rel_path, src) in loaded {
        let stripped = strip_kotlin_comments_and_strings(&src);
        let pkg = extract_package_name(&stripped)
            .map_err(|e| format!("modules/android/{}: {e}", rel_path.display()))?;
        if let Some(ref p) = pkg {
            if is_reserved_package(p) {
                return Err(format!(
                    "modules/android/{} declares reserved package `{p}`; use an app-owned package (e.g. `package myapp.views`)",
                    rel_path.display()
                ));
            }
        }
        if declares_top_level_exact_module(&stripped) {
            entry_packages.push((rel_path, pkg));
        }
        staged_sources.push(src);
    }

    let entry_src = match entry_packages.as_slice() {
        [] => {
            return Err(
                "modules/android/*.kt must define a top-level `fun exactModule(context: ExactModuleContext): ExactModule`"
                    .into(),
            );
        }
        [(_, Some(pkg))] => {
            let pkg_ref = format_kotlin_package_ref(pkg);
            format!(
                "package exact.android.app\n\n\
                 import exact.android.ExactModule\n\
                 import exact.android.ExactModuleContext\n\
                 import exact.android.ExactModuleEntry\n\
                 import {pkg_ref}.exactModule as exactAppModuleEntry\n\n\
                 class GeneratedExactModuleEntry : ExactModuleEntry {{\n\
                     override fun create(context: ExactModuleContext): ExactModule =\n\
                         exactAppModuleEntry(context)\n\
                 }}\n"
            )
        }
        [(path, None)] => {
            return Err(format!(
                "{} defines `fun exactModule(...)` without a `package` declaration; declare an app-owned package (e.g. `package myapp.views`)",
                path.display()
            ));
        }
        _ => {
            return Err(
                "multiple `fun exactModule(...)` definitions found in modules/android/*.kt; define exactly one"
                    .into(),
            );
        }
    };

    // Validation succeeded: refuse any existing symlink, file, or non-empty output directory so
    // a mistyped path can never destroy unrelated files, then stage in a private sibling directory
    // and publish atomically.
    let mut existed_empty_dir = false;
    match fs::symlink_metadata(out_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(format!(
                    "staging output {} already exists and is not an empty directory",
                    out_dir.display()
                ));
            }
            let mut entries = fs::read_dir(out_dir)
                .map_err(|e| format!("cannot inspect staging dir {}: {e}", out_dir.display()))?;
            if entries.next().is_some() {
                return Err(format!(
                    "staging output {} is not empty; pass a fresh or empty directory",
                    out_dir.display()
                ));
            }
            existed_empty_dir = true;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "cannot inspect staging dir {}: {e}",
                out_dir.display()
            ));
        }
    }
    let parent = out_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create staging parent {}: {e}", parent.display()))?;
    let mut tmp_dir = None;
    let pid = std::process::id();
    for attempt in 0u32..64 {
        let cand = parent.join(format!(".exact-nv-tmp-{pid}-{attempt}"));
        match fs::create_dir(&cand) {
            Ok(()) => {
                tmp_dir = Some(cand);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "cannot create staging temp dir {}: {e}",
                    cand.display()
                ));
            }
        }
    }
    let tmp_dir = tmp_dir.ok_or_else(|| {
        format!(
            "cannot allocate unique staging temp dir next to {}",
            out_dir.display()
        )
    })?;
    let write_res: Result<()> = (|| {
        for (idx, src) in staged_sources.iter().enumerate() {
            let dst = tmp_dir.join(format!("nv_{idx:04}.kt"));
            fs::write(&dst, src.as_bytes())
                .map_err(|e| format!("cannot write staged Kotlin {}: {e}", dst.display()))?;
        }
        let entry_path = tmp_dir.join("nv_entry.kt");
        fs::write(&entry_path, entry_src.as_bytes())
            .map_err(|e| format!("cannot write {}: {e}", entry_path.display()))?;
        #[cfg(not(unix))]
        if existed_empty_dir {
            fs::remove_dir(out_dir).map_err(|e| {
                format!(
                    "staging output {} is no longer empty or cannot be replaced: {e}",
                    out_dir.display()
                )
            })?;
        }
        #[cfg(unix)]
        let _ = existed_empty_dir;
        fs::rename(&tmp_dir, out_dir).map_err(|e| {
            format!(
                "cannot publish staged native views into {}: {e}",
                out_dir.display()
            )
        })?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    Ok(staged_sources.len())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn discover_kotlin_sources_sorts_nested_files_and_skips_dotfiles() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let android = app.join("modules/android");
        let sub = android.join("views");
        fs::create_dir_all(&sub).unwrap();
        fs::write(android.join("ZModule.kt"), "package myapp.views\n").unwrap();
        fs::write(sub.join("ACard.kt"), "package myapp.views\n").unwrap();
        fs::write(android.join(".Hidden.kt"), "package myapp.views\n").unwrap();
        fs::write(android.join("README.md"), "ignored").unwrap();

        let found = discover_kotlin_sources(&app).unwrap();
        assert_eq!(found.len(), 2);
        assert!(found[0].ends_with("modules/android/ZModule.kt"));
        assert!(found[1].ends_with("modules/android/views/ACard.kt"));
    }

    #[test]
    fn seeded_discover_kotlin_sources_refuses_escaping_and_dangling_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.kt");
        fs::write(&outside, "package myapp.views\n").unwrap();

        let app1 = dir.path().join("app1");
        fs::create_dir_all(app1.join("modules/android")).unwrap();
        symlink(&outside, app1.join("modules/android/Leak.kt")).unwrap();
        let err = discover_kotlin_sources(&app1).unwrap_err();
        assert!(err.contains("escapes modules/android"), "{err}");

        let app2 = dir.path().join("app2");
        fs::create_dir_all(app2.join("modules")).unwrap();
        let outside_dir = dir.path().join("outside_dir");
        fs::create_dir(&outside_dir).unwrap();
        symlink(&outside_dir, app2.join("modules/android")).unwrap();
        let err = discover_kotlin_sources(&app2).unwrap_err();
        assert!(err.contains("escapes the app directory"), "{err}");

        let app3 = dir.path().join("app3");
        fs::create_dir_all(app3.join("modules/android")).unwrap();
        symlink(
            dir.path().join("does-not-exist.kt"),
            app3.join("modules/android/Broken.kt"),
        )
        .unwrap();
        let err = discover_kotlin_sources(&app3).unwrap_err();
        assert!(err.contains("cannot resolve"), "{err}");
    }

    #[test]
    fn seeded_scanner_handles_templates_raw_quotes_semicolons_and_reserved_packages() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let android = app.join("modules/android");
        fs::create_dir_all(&android).unwrap();
        fs::write(android.join("Bad\nName.kt"), "package myapp.views\n").unwrap();
        let err = discover_kotlin_sources(&app).unwrap_err();
        assert!(err.contains("control characters"), "{err}");

        let complex = r#"
package myapp.views; import exact.android.*
// fun exactModule(context: ExactModuleContext): ExactModule
/* nested /* fun exactModule(c: ExactModuleContext) */ still comment */
val interpolated = "text: ${x.replace("\"", "'")} and ${if (a) "{" else "}"}"
val raw = """say "hi""""
class Inner { fun exactModule(c: ExactModuleContext) = Unit }
"#;
        let stripped = strip_kotlin_comments_and_strings(complex);
        assert_eq!(
            extract_package_name(&stripped).unwrap().as_deref(),
            Some("myapp.views")
        );
        assert!(!declares_top_level_exact_module(&stripped));

        // All Kotlin package header variants (file annotations, newlines, spaces/comments around
        // dots, backticks, semicolons without space) must parse cleanly so reserved checks apply.
        for (src, expected) in [
            (
                "package exact.android;import android.view.View\n",
                "exact.android",
            ),
            ("package\nexact.android\n", "exact.android"),
            (
                "@file:Suppress(\"UNUSED\") package exact.android\n",
                "exact.android",
            ),
            ("package dev . exact/*c*/.shell\n", "dev.exact.shell"),
            ("package `exact`.android\n", "exact.android"),
            (
                "@file:Suppress(\"UNUSED\") package myapp.views\n",
                "myapp.views",
            ),
        ] {
            let st = strip_kotlin_comments_and_strings(src);
            assert_eq!(
                extract_package_name(&st).unwrap().as_deref(),
                Some(expected),
                "source: {src}"
            );
        }
        // Malformed or duplicate `package` headers fail closed instead of returning None.
        for malformed in [
            "package\n",
            "package exact.\n",
            "package `unterminated\n",
            "package `foo bar`.baz\n",
            "package a.b\npackage c.d\n",
        ] {
            let st = strip_kotlin_comments_and_strings(malformed);
            assert!(
                extract_package_name(&st).is_err(),
                "malformed package header must fail closed: {malformed}"
            );
        }

        let with_entry = format!(
            "{complex}\nfun exactModule(context: ExactModuleContext): ExactModule = TODO()\n"
        );
        let stripped_entry = strip_kotlin_comments_and_strings(&with_entry);
        assert!(declares_top_level_exact_module(&stripped_entry));

        for bad in [
            "exact",
            "exact.android",
            "exact.android.app",
            "dev.exact.shell",
            "android.widget",
            "kotlin.collections",
            "java.lang",
        ] {
            assert!(is_reserved_package(bad), "{bad} must be reserved");
        }
        assert!(!is_reserved_package("myapp.views"));
        assert!(!is_reserved_package("exactapp.views"));
    }
}
