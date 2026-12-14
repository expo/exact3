// @ref LLP 1030.002 D4 — names are resolved by the kernel beneath owned handles.
use crate::Kind;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::{offset_of, size_of};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, Prefix};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::SystemServices::{
    FILE_PERSISTENT_ACLS, SECURITY_DESCRIPTOR_REVISION,
};
use windows_sys::Win32::System::IO::{IO_STATUS_BLOCK, OVERLAPPED};

pub fn refuse(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}
fn checked(status: NTSTATUS) -> io::Result<()> {
    if status < 0 {
        // SAFETY: this pure OS conversion accepts any NT status.
        Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ))
    } else {
        Ok(())
    }
}
fn name(value: &str) -> io::Result<Vec<u16>> {
    let base = value
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$")
        || ["COM", "LPT"].iter().any(|prefix| {
            base.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.contains(['/', '\\', ':', '\0', '*', '?', '"', '<', '>', '|'])
        || value.chars().any(|c| c < ' ')
        || value.ends_with(['.', ' '])
        || device
    {
        return Err(refuse("not a relative filesystem name"));
    }
    let encoded: Vec<_> = value.encode_utf16().collect();
    if encoded.len() > 255 {
        return Err(refuse("filesystem name too long"));
    }
    Ok(encoded)
}
fn validate(file: &File) -> io::Result<std::fs::Metadata> {
    let metadata = file.metadata()?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(refuse(
            "static app files cannot be symlinks or reparse points; root must be a real directory",
        ));
    }
    Ok(metadata)
}
fn open(
    parent: &File,
    leaf: &str,
    access: u32,
    disposition: u32,
    directory: bool,
) -> io::Result<File> {
    open_encoded(parent, name(leaf)?, access, disposition, directory, None)
}
fn open_encoded(
    parent: &File,
    mut encoded: Vec<u16>,
    access: u32,
    disposition: u32,
    directory: bool,
    security: Option<&mut SECURITY_DESCRIPTOR>,
) -> io::Result<File> {
    let mut unicode = UNICODE_STRING {
        Length: (encoded.len() * 2) as u16,
        MaximumLength: (encoded.len() * 2) as u16,
        Buffer: encoded.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &mut unicode,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: security.map_or(std::ptr::null_mut(), |s| std::ptr::from_mut(s).cast()),
        ..Default::default()
    };
    let mut handle = std::ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: all pointers refer to live, correctly sized values; the single
    // component is resolved relative to the live parent, never a rebuilt path.
    checked(unsafe {
        NtCreateFile(
            &mut handle,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attributes,
            &mut status,
            std::ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            disposition,
            FILE_OPEN_REPARSE_POINT
                | FILE_SYNCHRONOUS_IO_NONALERT
                | if directory { FILE_DIRECTORY_FILE } else { 0 },
            std::ptr::null(),
            0,
        )
    })?;
    // SAFETY: a successful NtCreateFile transfers ownership of a new handle.
    let file = unsafe { File::from_raw_handle(handle) };
    validate(&file)?;
    Ok(file)
}
/// Read the identity and attributes of the same file or directory.
pub fn metadata_with_identity(
    path: &Path,
    follow: bool,
) -> io::Result<(std::fs::Metadata, (u64, u64))> {
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if !follow {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(flags)
        .open(path)?;
    Ok((file.metadata()?, identity(&file)?))
}
pub fn identity(file: &File) -> io::Result<(u64, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is live and info has the required layout and size.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}
pub fn lock_exclusive(file: &File) -> io::Result<()> {
    let mut position = OVERLAPPED::default();
    // Locking outside the token permits verify() to read it on another handle.
    position.Anonymous.Anonymous.Offset = u32::MAX - 1;
    position.Anonymous.Anonymous.OffsetHigh = 0x7fff_ffff;
    // SAFETY: synchronous handle; position remains live until the call returns.
    if unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut position,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Validate the entire spelling before looking up a possibly missing component.
/// Only a missing name can mean that an optional toolchain record is absent.
pub fn open_confined(root: &File, relative: &Path) -> io::Result<File> {
    if !validate(root)?.is_dir() {
        return Err(refuse("expected a directory handle"));
    }
    let path = relative
        .to_str()
        .ok_or_else(|| refuse("non-Unicode path"))?;
    let (parent, leaf) =
        Directory(root.try_clone()?).into_parent(&path.replace('\\', "/"), false)?;
    parent.file(&leaf, libc::O_RDONLY)
}

pub struct Directory(pub File);
impl Directory {
    /// A directory cannot itself be byte-locked. Its named data stream
    /// shares the directory identity and leaves no child behind on rollback.
    pub fn lock_stream(&self) -> io::Result<File> {
        let file = open_encoded(
            &self.0,
            ":exact-cache.lock".encode_utf16().collect(),
            FILE_READ_DATA | FILE_WRITE_DATA,
            FILE_OPEN_IF,
            false,
            None,
        )?;
        if identity(&file)? != identity(&self.0)? {
            return Err(refuse("lock stream must belong to the cache directory"));
        }
        Ok(file)
    }

    pub fn private_child(&self, leaf: &str) -> io::Result<Self> {
        self.private(leaf, true).map(Self)
    }

    pub fn private_file(&self, leaf: &str) -> io::Result<File> {
        self.private(leaf, false)
    }

    fn private(&self, leaf: &str, directory: bool) -> io::Result<File> {
        let mut flags = 0;
        let null = std::ptr::null_mut();
        // SAFETY: only the flags output is requested and the handle remains live.
        if unsafe {
            GetVolumeInformationByHandleW(
                self.0.as_raw_handle(),
                null,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut flags,
                null,
                0,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if flags & FILE_PERSISTENT_ACLS == 0 {
            return Err(refuse(
                "private files require persistent access control lists",
            ));
        }
        let mut user = [0u64; 16];
        let mut acl = [0u64; 16];
        let mut length = 0;
        // SAFETY: -4 is GetCurrentProcessToken(). The aligned buffers each
        // fit the respective header and a maximum-size SID. Both outlive
        // the synchronous create, including the pointers in the descriptor.
        let mut security = unsafe {
            if GetTokenInformation(
                -4isize as HANDLE,
                TokenUser,
                user.as_mut_ptr().cast(),
                size_of_val(&user) as u32,
                &mut length,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let dacl = acl.as_mut_ptr().cast();
            if InitializeAcl(dacl, size_of_val(&acl) as u32, ACL_REVISION) == 0
                || AddAccessAllowedAce(dacl, ACL_REVISION, FILE_ALL_ACCESS, sid) == 0
            {
                return Err(io::Error::last_os_error());
            }
            SECURITY_DESCRIPTOR {
                Revision: SECURITY_DESCRIPTOR_REVISION as u8,
                Owner: sid,
                Control: SE_DACL_PRESENT | SE_DACL_PROTECTED,
                Dacl: dacl,
                ..Default::default()
            }
        };
        let access = if directory {
            FILE_LIST_DIRECTORY | FILE_TRAVERSE
        } else {
            FILE_WRITE_DATA
        };
        open_encoded(
            &self.0,
            name(leaf)?,
            access,
            FILE_CREATE,
            directory,
            Some(&mut security),
        )
    }

    pub fn root(path: &str, create: bool) -> io::Result<Self> {
        let mut parts = Path::new(path).components();
        let drive = match parts.next() {
            // `\\?\C:\…`, as `std::fs::canonicalize` spells a drive path, is the same path. The walk below
            // refuses the `.`, `..` and `/` that the verbatim spelling leaves unnormalized.
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive as char,
                _ => return Err(refuse("root requires an absolute local drive path")),
            },
            _ => return Err(refuse("root must be absolute")),
        };
        if parts.next() != Some(Component::RootDir) {
            return Err(refuse("root must be absolute"));
        }
        let file = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(format!("{drive}:\\"))?;
        validate(&file)?;
        let mut dir = Self(file);
        for part in parts {
            match part {
                Component::Normal(part) => {
                    dir = dir.child(
                        part.to_str().ok_or_else(|| refuse("non-Unicode path"))?,
                        create,
                    )?
                }
                _ => return Err(refuse("invalid root component")),
            }
        }
        Ok(dir)
    }
    pub fn child(&self, leaf: &str, create: bool) -> io::Result<Self> {
        open(
            &self.0,
            leaf,
            FILE_LIST_DIRECTORY | FILE_TRAVERSE,
            if create { FILE_OPEN_IF } else { FILE_OPEN },
            true,
        )
        .map(Self)
    }
    pub fn parent(&self, relative: &str, create: bool) -> io::Result<(Self, String)> {
        Self(self.0.try_clone()?).into_parent(relative, create)
    }
    fn into_parent(mut self, relative: &str, create: bool) -> io::Result<(Self, String)> {
        let parts: Vec<_> = relative.split('/').collect();
        for part in &parts {
            name(part)?;
        }
        for part in &parts[..parts.len() - 1] {
            self = self.child(part, create)?;
        }
        Ok((self, parts.last().unwrap().to_string()))
    }
    pub fn file(&self, leaf: &str, flags: i32) -> io::Result<File> {
        let mut access = 0;
        if flags & libc::O_WRONLY == 0 {
            access |= FILE_READ_DATA;
        }
        if flags & (libc::O_WRONLY | libc::O_RDWR) != 0 {
            access |= FILE_WRITE_DATA;
        }
        let disposition = if flags & libc::O_EXCL != 0 {
            access |= DELETE;
            FILE_CREATE
        } else if flags & libc::O_CREAT != 0 {
            FILE_OPEN_IF
        } else {
            FILE_OPEN
        };
        let file = open(&self.0, leaf, access, disposition, false)?;
        if !file.metadata()?.is_file() {
            return Err(refuse("static app files must be regular files"));
        }
        Ok(file)
    }
    pub fn read(&self, leaf: &str) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.file(leaf, libc::O_RDONLY)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
    /// Reads a regular file via this directory handle, failing closed if it exceeds `max_bytes`
    /// without allocating more than `max_bytes + 1` bytes (`LLP 1234` D2, `LLP 1238.001` D3).
    pub fn read_bounded(&self, leaf: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        let file = self.file(leaf, libc::O_RDONLY)?;
        let limit = (max_bytes as u64).saturating_add(1);
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes)?;
        if bytes.len() > max_bytes {
            return Err(refuse(format!(
                "file `{leaf}` exceeds {max_bytes}-byte read limit"
            )));
        }
        Ok(bytes)
    }
    pub fn kind(&self, leaf: &str) -> io::Result<Kind> {
        let file = open(&self.0, leaf, FILE_READ_ATTRIBUTES, FILE_OPEN, false)?;
        Self::file_kind(&file)
    }
    /// Returns the kind, last write and status change from one retained handle.
    /// Both times count 100 ns ticks since the Windows epoch.
    pub fn kind_with_times(&self, leaf: &str) -> io::Result<(Kind, i64, i64)> {
        let file = open(&self.0, leaf, FILE_READ_ATTRIBUTES, FILE_OPEN, false)?;
        let mut basic = FILE_BASIC_INFO::default();
        // SAFETY: the handle stays live and the output matches FileBasicInfo.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                std::ptr::from_mut(&mut basic).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok((
            Self::file_kind(&file)?,
            basic.LastWriteTime,
            basic.ChangeTime,
        ))
    }
    fn file_kind(file: &File) -> io::Result<Kind> {
        let info = file.metadata()?;
        Ok(Kind {
            directory: info.is_dir(),
            regular: info.is_file(),
            len: info.len(),
            identity: identity(file)?,
        })
    }
    pub fn names(&self) -> io::Result<Vec<String>> {
        let (names, _) = self.names_bounded(usize::MAX)?;
        Ok(names)
    }

    /// Enumerates up to `limit` direct child names via the retained directory handle,
    /// stopping immediately once `limit` entries are collected (`LLP 1238.001` D3).
    pub fn names_bounded(&self, limit: usize) -> io::Result<(Vec<String>, bool)> {
        // An empty NT relative name reopens the owned object, creating an
        // independent enumeration cursor without looking up its old pathname.
        let cursor = open_encoded(
            &self.0,
            Vec::new(),
            FILE_LIST_DIRECTORY,
            FILE_OPEN,
            true,
            None,
        )?;
        let mut storage = vec![0u64; 8192];
        let mut names = Vec::new();
        let mut truncated = false;
        let mut class = FileIdBothDirectoryRestartInfo;
        'outer: loop {
            // SAFETY: storage is aligned and holds 65536 writable bytes.
            if unsafe {
                GetFileInformationByHandleEx(
                    cursor.as_raw_handle(),
                    class,
                    storage.as_mut_ptr().cast(),
                    (storage.len() * 8) as u32,
                )
            } == 0
            {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    break;
                }
                return Err(error);
            }
            class = FileIdBothDirectoryInfo;
            let mut offset = 0;
            loop {
                let header = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if offset + size_of::<FILE_ID_BOTH_DIR_INFO>() > storage.len() * 8 {
                    return Err(refuse("invalid directory entry"));
                }
                // SAFETY: bounded aligned offset supplied by the OS (checked below).
                let entry = unsafe {
                    &*storage
                        .as_ptr()
                        .cast::<u8>()
                        .add(offset)
                        .cast::<FILE_ID_BOTH_DIR_INFO>()
                };
                let length = entry.FileNameLength as usize;
                if !length.is_multiple_of(2) || offset + header + length > storage.len() * 8 {
                    return Err(refuse("invalid directory name"));
                }
                // SAFETY: the preceding check bounds this variable-length UTF-16 field.
                let units =
                    unsafe { std::slice::from_raw_parts(entry.FileName.as_ptr(), length / 2) };
                let leaf = String::from_utf16(units).map_err(|_| refuse("non-Unicode filename"))?;
                if leaf != "." && leaf != ".." {
                    name(&leaf)?;
                    if names.len() >= limit {
                        truncated = true;
                        break 'outer;
                    }
                    names.push(leaf);
                }
                if entry.NextEntryOffset == 0 {
                    break;
                }
                let next = entry.NextEntryOffset as usize;
                if next < header + length || !next.is_multiple_of(8) {
                    return Err(refuse("invalid directory offset"));
                }
                offset += next;
            }
        }
        names.sort();
        Ok((names, truncated))
    }
    pub fn unlink(&self, leaf: &str) -> io::Result<()> {
        let file = open(&self.0, leaf, DELETE, FILE_OPEN, false)?;
        let info = FILE_DISPOSITION_INFORMATION { DeleteFile: true };
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: all structures are live and correctly sized; only this owned
        // file object is marked for deletion, with no further path resolution.
        checked(unsafe {
            NtSetInformationFile(
                file.as_raw_handle(),
                &mut status,
                (&info as *const FILE_DISPOSITION_INFORMATION).cast(),
                size_of::<FILE_DISPOSITION_INFORMATION>() as u32,
                FileDispositionInformation,
            )
        })
    }
    fn publish(&self, file: &File, leaf: &str, immutable: bool) -> io::Result<()> {
        let leaf = name(leaf)?;
        let length = (offset_of!(FILE_RENAME_INFORMATION, FileName) + leaf.len() * 2)
            .max(size_of::<FILE_RENAME_INFORMATION>());
        let mut buffer = vec![0usize; length.div_ceil(size_of::<usize>())];
        // FILE_LINK_INFORMATION and FILE_RENAME_INFORMATION have the same
        // documented layout, including ReplaceIfExists, parent, and UTF-16 name.
        const {
            assert!(
                offset_of!(FILE_RENAME_INFORMATION, FileName)
                    == offset_of!(FILE_LINK_INFORMATION, FileName)
            );
        }
        // SAFETY: aligned allocation includes the complete variable name field.
        unsafe {
            let info = &mut *buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
            info.Anonymous.ReplaceIfExists = !immutable;
            info.RootDirectory = self.0.as_raw_handle();
            info.FileNameLength = (leaf.len() * 2) as u32;
            std::ptr::copy_nonoverlapping(leaf.as_ptr(), info.FileName.as_mut_ptr(), leaf.len());
        }
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: file, parent, status, and variable-length information live
        // throughout the synchronous call; leaf is a validated single name.
        checked(unsafe {
            NtSetInformationFile(
                file.as_raw_handle(),
                &mut status,
                buffer.as_ptr().cast(),
                length as u32,
                if immutable {
                    FileLinkInformation
                } else {
                    FileRenameInformation
                },
            )
        })
    }
    pub fn write(
        &self,
        leaf: &str,
        bytes: &[u8],
        immutable: bool,
        token: &str,
    ) -> io::Result<&'static str> {
        self.write_checked(leaf, bytes, immutable, token, || Ok(()))
    }
    pub fn write_checked(
        &self,
        leaf: &str,
        bytes: &[u8],
        immutable: bool,
        token: &str,
        before_commit: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<&'static str> {
        self.write_with_sync(leaf, bytes, immutable, token, before_commit, true)
    }
    pub fn write_cached(
        &self,
        leaf: &str,
        bytes: &[u8],
        token: &str,
        before_commit: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<&'static str> {
        self.write_with_sync(leaf, bytes, true, token, before_commit, false)
    }
    fn write_with_sync(
        &self,
        leaf: &str,
        bytes: &[u8],
        immutable: bool,
        token: &str,
        before_commit: impl FnOnce() -> io::Result<()>,
        synchronize: bool,
    ) -> io::Result<&'static str> {
        let target = || match self.kind(leaf) {
            Ok(Kind { regular: true, .. }) => Ok(()),
            Ok(_) => Err(refuse("static app files must be regular files")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        target()?;
        if token.len() != 48 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(refuse("invalid temporary-file token"));
        }
        let temp = format!(".tmp-{}-{token}", std::process::id());
        let mut file = self.file(&temp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
        let result = (|| {
            file.write_all(bytes)?;
            if synchronize {
                file.sync_all()?;
            }
            before_commit()?;
            target()?;
            match self.publish(&file, leaf, immutable) {
                Ok(()) => Ok("written"),
                Err(e) if immutable && e.kind() == io::ErrorKind::AlreadyExists => {
                    if self.read(leaf)? == bytes {
                        Ok("present")
                    } else {
                        Err(refuse("immutable file exists with other bytes"))
                    }
                }
                Err(e) => Err(e),
            }
        })();
        drop(file);
        let _ = self.unlink(&temp);
        result
    }
}
