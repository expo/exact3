use exact_collection::Engine;
use exact_collection_api::origin::{EditDelivery, EditReply, OriginInterim, OriginPort, Write};
use exact_store_api::{Epoch, Refusal, Store, StoreDirectory};
use exact_store_faults::{Crash, Files, Image};
use exact_store_files::{FileInventory, FileLayer, FileNumber, Refusal as FileRefusal};
use exact_store_web::{Host, WebDirectory};
use std::{cell::RefCell, path::Path, rc::Rc};

#[allow(dead_code)]
#[path = "../origin/fixture.rs"]
mod fixture;
use fixture::*;

#[derive(Clone)]
pub(super) struct Disk {
    pub(super) files: Files,
    cuts: Rc<RefCell<Vec<Crash>>>,
}

impl Disk {
    pub(super) fn new(files: Files) -> Self {
        Self {
            files,
            cuts: Default::default(),
        }
    }

    pub(super) fn take_cuts(&self) -> Vec<Crash> {
        self.cuts.take()
    }

    fn record(&self) {
        self.cuts.borrow_mut().push(self.files.crash());
    }
}

impl FileInventory for Disk {
    fn present(&self) -> Vec<FileNumber> {
        self.files.present()
    }
}

impl FileLayer for Disk {
    fn len(&mut self, file: FileNumber) -> Result<u64, FileRefusal> {
        self.files.len(file)
    }

    fn read(&mut self, file: FileNumber, at: u64, out: &mut [u8]) -> Result<(), FileRefusal> {
        self.files.read(file, at, out)
    }

    fn write(&mut self, file: FileNumber, at: u64, bytes: &[u8]) -> Result<(), FileRefusal> {
        self.record();
        self.files.write(file, at, bytes)
    }

    fn truncate(&mut self, file: FileNumber, len: u64) -> Result<(), FileRefusal> {
        self.record();
        self.files.truncate(file, len)
    }

    fn flush(&mut self, file: FileNumber) -> Result<(), FileRefusal> {
        self.record();
        self.files.flush(file)
    }
}

impl Host for Disk {
    type Files = Self;

    fn files(&self, _: &Path) -> Result<Self::Files, Refusal> {
        Ok(self.clone())
    }

    fn claim_writer(&self, _: &mut Self::Files, _: Epoch) -> Result<(), Refusal> {
        // Each recovered image supplies a separate file set and one writer.
        Ok(())
    }

    fn busy(&self, _: &Path) -> bool {
        false
    }

    fn allowance(&self, _: &Self::Files) -> Option<u64> {
        None
    }
}

pub(super) fn open(disk: Disk) -> impl Store {
    WebDirectory::new(disk)
        .open(Path::new(PATH), EPOCH)
        .unwrap()
}

pub(super) fn for_images(cuts: Vec<Crash>, mut check: impl FnMut(Image)) -> usize {
    let mut count = 0;
    for cut in cuts {
        let states = cut.states(0, 20_000, 0);
        assert!(states.exhaustive);
        count += states.images.len();
        for (image, _) in states.images {
            check(image);
        }
    }
    count
}

#[test]
fn origin_file_crash_images_keep_the_strict_head() {
    let mut files = Files::default();
    for id in 0..=2 {
        files.create(id).unwrap();
        files.flush(id).unwrap();
    }
    let disk = Disk::new(files);
    let mut engine = Engine::new_origin(&SCHEMA, open(disk.clone()), APP, NAME).unwrap();
    disk.take_cuts();

    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let creation = |image, must_be_installed: bool| {
        let store = open(Disk::new(Files::from_image(image)));
        let catalog = store.get(b"O\x01\x01").unwrap();
        let mut head_key = exact_collection::storage::collection_prefix(ID).to_vec();
        head_key.push(8);
        let head = store.get(&head_key).unwrap();
        assert_eq!(catalog.is_some(), head.is_some());
        assert!(!must_be_installed || head.is_some());
    };
    let creation_cuts = disk.take_cuts();
    assert!(!creation_cuts.is_empty());
    let creation_images = for_images(creation_cuts, |image| creation(image, false))
        + for_images(vec![disk.files.crash()], |image| creation(image, true));

    let mut model = OriginInterim::admit(&SCHEMA, APP, NAME).unwrap();
    assert_eq!(model.open(APP, NAME), Ok(zero));
    let initial = input(
        1,
        zero,
        vec![Write::Add(row("a", "old")), Write::Add(row("b", "old"))],
    );
    assert_eq!(engine.edit(initial.clone()), model.edit(initial));
    let old = model.head().unwrap();
    let old_views = views(&model);
    disk.take_cuts();

    let edit = input(
        2,
        old,
        vec![
            Write::Add(row("c", "new")),
            Write::Put(row("a", "new")),
            Write::Remove(key("b")),
        ],
    );
    let want = model.edit(edit.clone());
    let EditDelivery::Answer(EditReply::Committed { head: new, .. }) = want else {
        panic!("the model accepts the control edit");
    };
    assert_eq!(engine.edit(edit), want);
    let recover = |image, must_be_new: bool| {
        let store = open(Disk::new(Files::from_image(image)));
        let mut reopened = Engine::new_origin(&SCHEMA, store, APP, NAME).unwrap();
        let head = OriginPort::open(&mut reopened, APP, NAME).unwrap();
        if head == old && !must_be_new {
            assert_eq!(views(&reopened), old_views);
        } else {
            assert_eq!(head, new);
            compare(&reopened, &model).unwrap();
        }
    };
    let edit_cuts = disk.take_cuts();
    assert!(!edit_cuts.is_empty());
    let edit_images = for_images(edit_cuts, |image| recover(image, false))
        + for_images(vec![disk.files.crash()], |image| recover(image, true));
    println!(
        "{creation_images} creation images and {edit_images} edit images through file-model cuts"
    );
}
