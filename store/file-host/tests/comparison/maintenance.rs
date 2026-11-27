use super::{
    session::{Request, Session},
    workload::{change, count_io, disk, durability, put, shape, Reading, Shape},
    FileIo,
};
use exact_store_api::{Batch, Durability, Refusal, Store};
use std::{
    path::Path,
    time::{Duration, Instant},
};

struct Fill<'a> {
    path: &'a Path,
    shape: Shape,
    next_edit: Instant,
    edits: Vec<u64>,
    slices: Vec<u64>,
    peak: u64,
    fill_io: FileIo,
    slice_io: FileIo,
    edit_io: FileIo,
}

impl Fill<'_> {
    fn record_disk(&mut self) {
        self.peak = self.peak.max(disk(self.path).0);
    }

    fn slice<S: Store>(
        &mut self,
        store: &mut Session<'_, S>,
        pending: Option<Request>,
    ) -> Result<bool, Refusal> {
        let start = Instant::now();
        let more = match pending {
            Some(request) => store.pending(request)?,
            None => store.maintain()?,
        };
        self.slices.push(super::nanos(start));
        count_io(&mut self.slice_io, store.take());
        self.record_disk();
        Ok(more)
    }

    fn publish_edits<S: Store>(&mut self, store: &mut Session<'_, S>) -> Result<(), Refusal> {
        while self.next_edit <= Instant::now() {
            let edit = change(self.shape, 0, self.edits.len() as u32 + 1);
            let batch = Batch::new([edit]).unwrap();
            store.commit_with(&batch, Durability::Strict, |store, request| {
                count_io(&mut self.edit_io, store.take());
                self.slice(store, Some(request)).map(|_| ())
            })?;
            self.edits.push(super::nanos(self.next_edit));
            count_io(&mut self.edit_io, store.take());
            self.next_edit += Duration::from_millis(500);
            self.record_disk();
        }
        Ok(())
    }

    fn offer<S: Store>(
        &mut self,
        store: &mut Session<'_, S>,
        batch: &Batch,
        mode: Durability,
        schedule_edits: bool,
    ) {
        store
            .commit_with(batch, mode, |store, request| {
                count_io(&mut self.fill_io, store.take());
                self.slice(store, Some(request))?;
                if schedule_edits {
                    self.publish_edits(store)?;
                }
                Ok(())
            })
            .unwrap();
        count_io(&mut self.fill_io, store.take());
        self.record_disk();
    }
}

pub(super) fn run<S: Store>(reading: Reading<'_>, mut store: Session<'_, S>, path: &Path) {
    let shape = shape(reading.shape);
    let chunk = shape.chunk();
    let start = Instant::now();
    let mut fill = Fill {
        path,
        shape,
        next_edit: start,
        edits: Vec::new(),
        slices: Vec::new(),
        peak: disk(path).0,
        fill_io: FileIo::default(),
        slice_io: FileIo::default(),
        edit_io: FileIo::default(),
    };
    for (i, at) in (0..shape.rows).step_by(chunk).enumerate() {
        let end = shape.rows.min(at + chunk as u32);
        let batch = Batch::new((at..end).map(|index| {
            let id = ((u64::from(index) * 7_919) % u64::from(shape.rows)) as u32;
            put(shape, id)
        }))
        .unwrap();
        fill.offer(&mut store, &batch, durability(i), i > 0);
        if i == 0 {
            // The first chunk creates the row; edits can now be scheduled.
            fill.next_edit = Instant::now();
        }
        fill.publish_edits(&mut store).unwrap();
        fill.slice(&mut store, None).unwrap();
        fill.publish_edits(&mut store).unwrap();
    }
    fill.offer(&mut store, &Batch::default(), Durability::Strict, true);
    let rest = Instant::now();
    while fill.slice(&mut store, None).unwrap() {
        assert!(
            rest.elapsed() < Duration::from_secs(120),
            "maintenance did not settle"
        );
    }
    let rest_ns = super::nanos(rest);
    let bytes = disk(path);
    let edit_bytes = if shape.mixed { 104 } else { 204 };
    let input = shape.payload() + fill.edits.len() as u64 * edit_bytes;
    count_io(&mut fill.fill_io, fill.slice_io);
    count_io(&mut fill.fill_io, fill.edit_io);
    reading.row(
        "scattered-fill",
        start,
        fill.fill_io,
        input,
        shape.rows.into(),
    );
    reading.samples("fill-strict-edits", &fill.edits, fill.edit_io, 0, 0);
    reading.samples("fill-maintenance", &fill.slices, fill.slice_io, 0, 0);
    reading.samples(
        "fill-rest",
        &[rest_ns],
        FileIo::default(),
        fill.peak.max(bytes.0),
        bytes.0,
    );
    reading.resting(bytes, shape.payload());
    let found = store.get(&0_u32.to_be_bytes()).unwrap().unwrap();
    assert_eq!(
        &found[found.len() - 4..],
        &(fill.edits.len() as u32).to_be_bytes()
    );
}
