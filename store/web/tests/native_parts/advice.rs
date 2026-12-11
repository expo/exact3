use super::*;

#[test]
fn advice_names_only_nonempty_extents_in_a_listed_value_file() {
    let file = RunFile {
        number: 2,
        values: true,
        end: UNIT + 1024,
        ..RunFile::default()
    };
    let part = RunFile {
        number: 3,
        values: false,
        ..file
    };
    let files = [(file.number, file), (part.number, part)]
        .into_iter()
        .collect();
    let valid = Pointer {
        file: file.number,
        offset: UNIT,
        length: 1024,
        checksum: 0,
    };
    assert!(check_value_range(&files, valid).is_ok());
    let mut invalid = Vec::new();
    for (bad, reason) in [
        (Pointer { length: 0, ..valid }, "zero length"),
        (
            Pointer { file: 99, ..valid },
            "retired number absent from root",
        ),
        (
            Pointer {
                offset: u64::MAX - 7,
                ..valid
            },
            "end overflows",
        ),
        (
            Pointer {
                offset: UNIT - 1,
                ..valid
            },
            "starts in header",
        ),
        (
            Pointer {
                file: part.number,
                ..valid
            },
            "a part file",
        ),
        (
            Pointer {
                offset: UNIT + 1,
                ..valid
            },
            "past the published end",
        ),
    ] {
        assert!(check_value_range(&files, bad).is_err());
        let extents = Gather::plan(&files, &[&valid.encode(), &bad.encode()]).extents;
        if extents != [(file.number, UNIT, 1024)] {
            invalid.push((reason, extents));
        }
    }
    assert!(
        invalid.is_empty(),
        "advice names invalid extents: {invalid:?}"
    );
}

#[test]
fn oversize_pointer_length_past_batch_limit_is_refused_before_allocation() {
    let huge_file = RunFile {
        number: 2,
        values: true,
        end: u64::from(u32::MAX) + UNIT,
        ..RunFile::default()
    };
    let files = [(huge_file.number, huge_file)].into_iter().collect();
    let max_ok = Pointer {
        file: huge_file.number,
        offset: UNIT,
        length: MAX_BATCH_BYTES as u32,
        checksum: 0,
    };
    assert!(check_value_range(&files, max_ok).is_ok());

    for bad_len in [MAX_BATCH_BYTES as u32 + 1, u32::MAX] {
        let bad = Pointer {
            file: huge_file.number,
            offset: UNIT,
            length: bad_len,
            checksum: 0,
        };
        assert!(matches!(
            check_value_range(&files, bad),
            Err(Refusal::CannotRecover { .. })
        ));
        let gather = Gather::plan(&files, &[&bad.encode()]);
        assert!(
            gather.extents.is_empty(),
            "oversize pointer {bad_len} must not schedule an extent"
        );
    }
}

#[test]
fn values_checks_file_length_before_allocating_value_buffers() {
    use super::super::{Layout, Parts, RunFiles};
    use exact_store_files::{FileLayer, Refusal as FileRefusal};

    struct ShortFileHost;
    impl FileLayer for ShortFileHost {
        fn len(&mut self, _file: u32) -> Result<u64, FileRefusal> {
            Ok(UNIT)
        }
        fn read(&mut self, _file: u32, _offset: u64, _out: &mut [u8]) -> Result<(), FileRefusal> {
            panic!("must not read after run_extent fails");
        }
        fn write(&mut self, _file: u32, _offset: u64, _bytes: &[u8]) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn truncate(&mut self, _file: u32, _len: u64) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn flush(&mut self, _file: u32) -> Result<(), FileRefusal> {
            unreachable!()
        }
    }
    impl RunFiles for ShortFileHost {
        fn layout(&self) -> Option<Layout> {
            None
        }
        fn publish_layout(&mut self, _: &Layout, _: u32) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn stage_runs(&mut self, _: &[(u32, bool)]) -> Result<Vec<u64>, FileRefusal> {
            unreachable!()
        }
        fn reserve_runs(&mut self, _: &[(u32, u64)]) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn run_extent(&mut self, _file: u32) -> Result<(u64, u64), FileRefusal> {
            Ok((UNIT, UNIT))
        }
        fn check_run(&mut self, _: u32) -> Result<(), FileRefusal> {
            Ok(())
        }
        fn read_into(
            &mut self,
            _file: u32,
            _offset: u64,
            _outs: &mut [&mut [u8]],
        ) -> Result<(), FileRefusal> {
            panic!("must not call read_into when backing file is shorter than published end");
        }
        fn advise(&mut self, _: &[(u32, u64, u64)]) -> Result<(), FileRefusal> {
            Ok(())
        }
    }

    let mut parts = Parts::for_test(
        Layout {
            store: 7,
            files: vec![RunFile {
                number: 2,
                id: 1,
                end: UNIT + MAX_BATCH_BYTES as u64,
                referenced: MAX_BATCH_BYTES as u64,
                values: true,
            }],
            ..Layout::default()
        },
        true,
    );
    let ptr = Pointer {
        file: 2,
        offset: UNIT,
        length: MAX_BATCH_BYTES as u32,
        checksum: 0,
    }
    .encode();
    let mut host = ShortFileHost;
    let res = parts.values(&mut host, &[&ptr], false);
    assert!(matches!(res, Err(Refusal::CannotRecover { .. })));
    parts.start_reading();
}

#[test]
fn prepare_tables_refuses_cyclic_same_level_pages() {
    use super::super::super::parts::table::{Ref, PAGE};
    use super::super::{Layout, Parts, RunFiles};
    use exact_store_files::{FileLayer, Refusal as FileRefusal};

    fn inner_page(level: u8, child: Ref) -> (Vec<u8>, u32) {
        let mut page = vec![0u8; PAGE];
        page[0] = level;
        page[2..4].copy_from_slice(&1u16.to_le_bytes());
        let mut at = 60usize;
        page[at..at + 2].copy_from_slice(&1u16.to_le_bytes());
        at += 2;
        page[at] = b'a';
        at += 1;
        page[at..at + 4].copy_from_slice(&child.file.to_le_bytes());
        at += 4;
        page[at..at + 8].copy_from_slice(&child.offset.to_le_bytes());
        at += 8;
        page[at..at + 4].copy_from_slice(&child.checksum.to_le_bytes());
        let sum = checksum(&[&page[..PAGE - 4]]);
        page[PAGE - 4..].copy_from_slice(&sum.to_le_bytes());
        (page, sum)
    }

    let (p2_bytes, p2_sum) = inner_page(
        1,
        Ref {
            file: 2,
            offset: UNIT,
            checksum: 0,
        },
    );
    let p2_ref = Ref {
        file: 2,
        offset: UNIT + PAGE as u64,
        checksum: p2_sum,
    };
    let (p1_bytes, p1_sum) = inner_page(1, p2_ref);
    let p1_ref = Ref {
        file: 2,
        offset: UNIT,
        checksum: p1_sum,
    };

    let mut file_bytes = super::super::super::run_header(7, 1, false);
    file_bytes.resize(UNIT as usize, 0);
    file_bytes.extend_from_slice(&p1_bytes);
    file_bytes.extend_from_slice(&p2_bytes);

    struct OneFile(Vec<u8>);
    impl FileLayer for OneFile {
        fn len(&mut self, _: u32) -> Result<u64, FileRefusal> {
            Ok(self.0.len() as u64)
        }
        fn read(&mut self, _file: u32, offset: u64, out: &mut [u8]) -> Result<(), FileRefusal> {
            let start = offset as usize;
            out.copy_from_slice(&self.0[start..start + out.len()]);
            Ok(())
        }
        fn write(&mut self, _: u32, _: u64, _: &[u8]) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn truncate(&mut self, _: u32, _: u64) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn flush(&mut self, _: u32) -> Result<(), FileRefusal> {
            unreachable!()
        }
    }
    impl RunFiles for OneFile {
        fn layout(&self) -> Option<Layout> {
            None
        }
        fn publish_layout(&mut self, _: &Layout, _: u32) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn stage_runs(&mut self, _: &[(u32, bool)]) -> Result<Vec<u64>, FileRefusal> {
            unreachable!()
        }
        fn reserve_runs(&mut self, _: &[(u32, u64)]) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn run_extent(&mut self, _: u32) -> Result<(u64, u64), FileRefusal> {
            let len = self.0.len() as u64;
            Ok((len, len))
        }
        fn check_run(&mut self, _: u32) -> Result<(), FileRefusal> {
            Ok(())
        }
        fn read_into(&mut self, _: u32, _: u64, _: &mut [&mut [u8]]) -> Result<(), FileRefusal> {
            unreachable!()
        }
        fn advise(&mut self, _: &[(u32, u64, u64)]) -> Result<(), FileRefusal> {
            Ok(())
        }
    }

    let mut parts = Parts::for_test(
        Layout {
            store: 7,
            tables: vec![p1_ref],
            files: vec![RunFile {
                number: 2,
                id: 1,
                end: file_bytes.len() as u64,
                referenced: (2 * PAGE) as u64,
                values: false,
            }],
            ..Layout::default()
        },
        true,
    );
    parts.start_reading();
    let mut host = OneFile(file_bytes);
    assert!(matches!(
        parts.prepare_tables(&mut host),
        Err(Refusal::CannotRecover { .. })
    ));
}
