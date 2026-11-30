use std::convert::Infallible;

use exact_sync_api::{
    Batch, CallError, Commit, Core, Edit, Fork, Handle, Intent, Limits, Owner, Port, RowChanges,
    Rows, Stored, ViewRow, Write, WrongPeer,
};
use exact_sync_client::ReferenceClient;
use sha2::{Digest, Sha256};

pub const INCARNATION: u64 = 0x1020_3040_5060_7080;
pub const INSTALLATION: [u8; 16] = *b"installation-one";
pub const OTHER_INSTALLATION: [u8; 16] = [0xf2; 16];
pub const LIMITS: Limits = Limits {
    run: 2,
    kept: 8,
    rows: 2,
    gone: 2,
    pending: 8,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub head: usize,
    pub pending: usize,
    pub kept: usize,
    pub confirmed: usize,
    pub position: usize,
    pub device_only: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Memory {
    pub stored: Stored,
    pub durable: bool,
    device: Rows,
    pub loads: usize,
    pub commits: usize,
    pub effects: Effects,
    pub last_strict: Option<bool>,
    pub unknown: Option<bool>,
}

impl Port for Memory {
    type Error = Infallible;

    fn load(&mut self) -> Result<(Stored, bool), Self::Error> {
        self.loads += 1;
        Ok((self.stored.clone(), self.durable))
    }

    fn commit(&mut self, batch: &Batch) -> Commit<Self::Error> {
        self.commits += 1;
        self.effects = Effects {
            head: usize::from(batch.head.is_some()),
            pending: batch.pending.len(),
            kept: batch.kept.len(),
            confirmed: match &batch.confirmed {
                RowChanges::Edit(edits) => edits.len(),
                RowChanges::Replace(rows) => rows.len(),
            },
            position: usize::from(batch.position.is_some()),
            device_only: batch.device_only.len(),
        };
        self.last_strict = Some(batch.strict);
        let unknown = self.unknown.take();
        if unknown == Some(false) {
            return Commit::Unknown;
        }
        self.stored.apply_in_place(batch);
        for edit in &batch.device_only {
            match &edit.value {
                Some(value) => self.device.insert(edit.key.clone(), value.clone()),
                None => self.device.remove(&edit.key),
            };
        }
        self.durable = unknown.is_none() && batch.strict;
        if unknown.is_some() {
            Commit::Unknown
        } else {
            Commit::Applied
        }
    }
}

impl Fork for Memory {
    fn fork(&self) -> Self {
        self.clone()
    }
}

impl Memory {
    pub fn device_only(&self) -> &Rows {
        &self.device
    }
    pub fn last_saved(&self) -> u64 {
        self.stored.last_saved()
    }
    pub fn frontier(&self) -> u64 {
        self.stored.frontier()
    }
    pub fn position(&self) -> u64 {
        self.stored.position
    }
    pub fn confirmed(&self) -> &Rows {
        &self.stored.confirmed
    }
}

pub type ClientOwner = Owner<ReferenceClient, Memory>;

pub struct Store {
    pub owner: ClientOwner,
    pub limits: Limits,
}

impl Store {
    pub fn new(limits: Limits) -> Self {
        let mut owner =
            ClientOwner::open(Memory::default(), INCARNATION, INSTALLATION, limits).unwrap();
        assert_eq!(owner.certify(), Ok(0));
        assert_eq!(owner.fork().into_port().last_strict, Some(true));
        Self { owner, limits }
    }

    pub fn open(&self, mut image: Memory, durable: bool) -> ClientOwner {
        image.durable = durable;
        let reopened =
            ClientOwner::open(image, INCARNATION, OTHER_INSTALLATION, self.limits).unwrap();
        assert_eq!(reopened.poll(handle(0)), Err(CallError::Uncertified));
        reopened
    }

    pub fn applied<T, R: std::fmt::Debug>(
        &self,
        answer: Result<T, CallError<Infallible, R>>,
        expected_strict: bool,
    ) -> T {
        let told = answer.unwrap();
        let image = self.image();
        assert_eq!(image.last_strict, Some(expected_strict));
        let window = self.owner.window().unwrap();
        let mut reopened = self.open(image.clone(), expected_strict);
        assert_eq!(reopened.first_view().unwrap(), window);
        assert_eq!(reopened.certify(), Ok(image.last_saved()));
        assert_eq!(reopened.poll(handle(0)), Ok(exact_sync_api::Poll::NotSaved));
        assert_eq!(reopened.writes(), self.owner.writes());
        assert_eq!(
            self.owner.request(),
            Ok(ReferenceClient::request(&image.stored, self.limits))
        );
        assert_eq!(self.owner.first_view().unwrap(), window);
        assert!(matches!(
            ClientOwner::open(image, INCARNATION ^ 1, INSTALLATION, self.limits),
            Err((_, CallError::Refused(WrongPeer)))
        ));
        told
    }

    pub fn save(&mut self, intent: Intent) -> Handle {
        let step = self.owner.act(&intent, &[]);
        self.applied(step, true).0
    }

    /// Exercise reads of already stored bytes the current codec cannot produce.
    pub fn seed_pending(&mut self, operation: Vec<u8>) -> Handle {
        let mut image = self.image();
        let mut head = image.stored.head.clone().unwrap();
        head.last_saved += 1;
        let handle = handle(head.last_saved);
        assert_eq!(
            image.commit(&Batch {
                strict: true,
                head: Some(head),
                pending: [(handle.number, Some(operation))].into(),
                ..Batch::default()
            }),
            Commit::Applied
        );
        self.owner = self.open(image, true);
        assert_eq!(self.owner.certify(), Ok(handle.number));
        handle
    }

    pub fn install(&mut self, packet: &[u8], strict: bool) {
        let answer = self.owner.install(packet);
        self.applied(answer, strict);
    }

    pub fn writes(&self) -> Vec<Write> {
        self.owner.writes().unwrap()
    }

    pub fn image(&self) -> Memory {
        self.owner.fork().into_port()
    }
}

pub fn handle(number: u64) -> Handle {
    Handle {
        installation: INSTALLATION,
        number,
    }
}

pub fn edit(key: &[u8], value: Option<&[u8]>) -> Edit {
    Edit {
        key: key.to_vec(),
        value: value.map(<[u8]>::to_vec),
    }
}

pub fn add(title: &[u8]) -> Intent {
    add_with_key(b"note", title)
}

pub fn add_with_key(key: &[u8], title: &[u8]) -> Intent {
    Intent::Add {
        key: key.to_vec(),
        title: title.to_vec(),
    }
}

pub fn replace(key: &[u8], title: &[u8]) -> Intent {
    Intent::Replace {
        key: key.to_vec(),
        title: title.to_vec(),
    }
}

pub fn append(key: &[u8], text: &[u8]) -> Intent {
    Intent::Append {
        key: key.to_vec(),
        text: text.to_vec(),
    }
}

pub fn remove(key: &[u8]) -> Intent {
    Intent::Remove { key: key.to_vec() }
}

pub fn field(packet: &mut Vec<u8>, bytes: &[u8]) {
    packet.extend(u16::try_from(bytes.len()).unwrap().to_be_bytes());
    packet.extend(bytes);
}

pub fn operation(tag: u8, key: &[u8], content: Option<&[u8]>) -> Vec<u8> {
    let mut packet = vec![tag];
    field(&mut packet, key);
    if let Some(content) = content {
        field(&mut packet, content);
    }
    packet
}

pub fn row(title: &[u8], body: &[u8]) -> Vec<u8> {
    let mut packet = Vec::new();
    field(&mut packet, title);
    field(&mut packet, body);
    packet
}

pub fn view(key: &[u8], title: &[u8], body: &[u8], pending: bool) -> ViewRow {
    ViewRow {
        key: key.to_vec(),
        row: row(title, body),
        pending,
    }
}

pub fn chain(operations: &[&[u8]]) -> [u8; 32] {
    let mut initial = b"numbered/1/chain".to_vec();
    initial.extend(INSTALLATION);
    initial.extend(INCARNATION.to_be_bytes());
    let mut value: [u8; 32] = Sha256::digest(initial).into();
    for operation in operations {
        let mut input = b"numbered/1/operation".to_vec();
        input.extend(*operation);
        let mut next = value.to_vec();
        next.extend(Sha256::digest(input));
        value = Sha256::digest(next).into();
    }
    value
}

pub fn request(
    base: u64,
    acknowledged: u64,
    first: u64,
    digest: [u8; 32],
    operations: &[&[u8]],
) -> Vec<u8> {
    let mut packet = vec![1];
    packet.extend(INCARNATION.to_be_bytes());
    packet.extend(INSTALLATION);
    for number in [base, acknowledged, first] {
        packet.extend(number.to_be_bytes());
    }
    packet.extend(digest);
    packet.extend(u16::try_from(operations.len()).unwrap().to_be_bytes());
    for operation in operations {
        field(&mut packet, operation);
    }
    packet
}

type RowParts<'a> = (&'a [u8], &'a [u8]);
pub type Change<'a> = (&'a [u8], Option<RowParts<'a>>);

#[derive(Clone, Copy)]
pub struct Response<'a> {
    pub kind: u8,
    pub incarnation: u64,
    pub installation: [u8; 16],
    pub base: u64,
    pub position: u64,
    pub frontier: u64,
    pub acknowledged: u64,
    pub chain: [u8; 32],
    pub images: &'a [Change<'a>],
    pub outcomes: &'a [(u64, Option<u8>)],
}

impl Response<'_> {
    pub fn at(position: u64, operations: &[&[u8]]) -> Self {
        Self {
            kind: 0,
            incarnation: INCARNATION,
            installation: INSTALLATION,
            base: 0,
            position,
            frontier: operations.len() as u64,
            acknowledged: 0,
            chain: chain(operations),
            images: &[],
            outcomes: &[],
        }
    }

    pub fn packet(self) -> Vec<u8> {
        let mut packet = vec![2, self.kind];
        packet.extend(self.incarnation.to_be_bytes());
        packet.extend(self.installation);
        for number in [self.base, self.position, self.frontier, self.acknowledged] {
            packet.extend(number.to_be_bytes());
        }
        packet.extend(self.chain);
        packet.extend(u16::try_from(self.images.len()).unwrap().to_be_bytes());
        for (key, image) in self.images {
            field(&mut packet, key);
            if let Some((title, body)) = image {
                packet.push(1);
                packet.extend(row(title, body));
            } else {
                packet.push(0);
            }
        }
        packet.extend(u16::try_from(self.outcomes.len()).unwrap().to_be_bytes());
        for (number, reason) in self.outcomes {
            packet.extend(number.to_be_bytes());
            match reason {
                Some(reason) => packet.extend([2, *reason]),
                None => packet.push(1),
            }
        }
        packet
    }
}
