use std::path::Path;

#[cfg(target_os = "android")]
pub(super) fn snapshot(path: &Path, phase: &str) -> Option<tempfile::TempDir> {
    // Each cold phase gets different inodes. A dirty or pinned page belonging
    // to the source or a prior copy cannot keep those inodes resident.
    for attempt in 1..=4 {
        let copy = tempfile::tempdir_in(path.parent().unwrap()).unwrap();
        crate::workload::copy_files(path, copy.path());
        if evict(copy.path(), phase) {
            if attempt > 1 {
                eprintln!("cold {phase}: verified on snapshot {attempt}");
            }
            return Some(copy);
        }
    }
    None
}

#[cfg(not(target_os = "android"))]
pub(super) fn snapshot(_: &Path, _: &str) -> Option<tempfile::TempDir> {
    None
}

#[cfg(target_os = "android")]
mod android {
    use rustix::{
        fs::{fadvise, Advice},
        mm::{mmap, munmap, MapFlags, ProtFlags},
    };
    use std::{ffi::c_void, fs, io, path::Path, ptr::null_mut, thread, time::Duration};

    unsafe extern "C" {
        fn mincore(addr: *mut c_void, length: usize, vec: *mut u8) -> std::ffi::c_int;
    }

    pub(super) fn evict(path: &Path, phase: &str) -> io::Result<bool> {
        let mut files = Vec::new();
        for entry in crate::workload::files(path) {
            let file = fs::File::open(&entry)?;
            let len = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
            if len != 0 {
                file.sync_all()?;
                files.push((entry.strip_prefix(path).unwrap().to_owned(), file, len));
            }
        }
        assert!(!files.is_empty(), "cold verification needs a store image");
        for attempt in 1..=8 {
            for (_, file, _) in &files {
                fadvise(file, 0, None, Advice::DontNeed)?;
            }
            let mut resident = Vec::new();
            for (name, file, len) in &files {
                let (count, total) = residency(file, *len)?;
                if count != 0 {
                    resident.push((name, count, total));
                }
            }
            if resident.is_empty() {
                if attempt > 1 {
                    eprintln!("cold {phase}: verified on attempt {attempt}");
                }
                return Ok(true);
            }
            eprintln!("cold {phase}: attempt {attempt}, resident {resident:?}");
            if attempt < 8 {
                // Let pending kernel work finish before trying eviction again.
                thread::sleep(Duration::from_millis(25));
            }
        }
        Ok(false)
    }

    fn residency(file: &fs::File, len: usize) -> io::Result<(usize, usize)> {
        let mut pages = vec![0; len.div_ceil(rustix::param::page_size())];
        // The verification mapping has no access permissions and faults in no pages.
        unsafe {
            let addr = mmap(
                null_mut(),
                len,
                ProtFlags::empty(),
                MapFlags::SHARED,
                file,
                0,
            )?;
            let checked = mincore(addr, len, pages.as_mut_ptr());
            let error = (checked != 0).then(io::Error::last_os_error);
            munmap(addr, len)?;
            if let Some(error) = error {
                return Err(error);
            }
        }
        Ok((
            pages.iter().filter(|page| *page & 1 != 0).count(),
            pages.len(),
        ))
    }

    #[cfg(test)]
    #[test]
    fn seeded_resident_mapping_refuses_cold() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image");
        fs::write(&path, vec![42; rustix::param::page_size()]).unwrap();
        let file = fs::File::open(path).unwrap();
        let len = rustix::param::page_size();
        assert!(evict(directory.path(), "before seed").unwrap());
        unsafe {
            let addr = mmap(null_mut(), len, ProtFlags::READ, MapFlags::SHARED, &file, 0).unwrap();
            assert_eq!(addr.cast::<u8>().read_volatile(), 42);
            assert!(!evict(directory.path(), "seeded mapping").unwrap());
            munmap(addr, len).unwrap();
        }
        assert!(evict(directory.path(), "after seed").unwrap());
    }
}

#[cfg(target_os = "android")]
fn evict(path: &Path, phase: &str) -> bool {
    match android::evict(path, phase) {
        Ok(verified) => verified,
        Err(error) => {
            eprintln!("cold {phase}: cache verification failed: {error}");
            false
        }
    }
}
