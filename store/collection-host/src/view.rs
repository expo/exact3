use crate::schema::SCHEMA;
use exact_collection::Engine;
use exact_collection_api::{decode, encode, Demand, Receipt, Refusal, Wire};
use exact_store_api::Store;

pub(crate) const OPEN_VIEW: u8 = 7;
pub(crate) const MOVE_VIEW: u8 = 8;
pub(crate) const CLOSE_VIEW: u8 = 9;
pub(crate) const RETURN_CREDIT: u8 = 10;
pub(crate) const CANCEL_VIEW: u8 = 11;
pub(crate) const OPEN_PROJECTED_VIEW: u8 = 12;

pub(crate) type Answer = Result<Option<Vec<u8>>, &'static str>;

/// The request ID and the lease it opened. The engine never issues lease zero,
/// so the empty port costs no tag beyond the two words.
#[derive(Default)]
pub(crate) struct ViewPort {
    active: Option<(u64, std::num::NonZeroU64)>,
}

const _: () = assert!(size_of::<ViewPort>() == 16);

impl ViewPort {
    pub(crate) fn lease(&self) -> u64 {
        self.active.map_or(0, |(_, lease)| lease.get())
    }

    pub(crate) fn read(
        &mut self,
        engine: &mut Engine<'_, impl Store>,
        grant: u64,
        op: u8,
        mut bytes: &[u8],
    ) -> Answer {
        let demand = |bytes| decode::<Demand>(&SCHEMA, bytes).map_err(|_| "supply a window demand");
        let id = match op {
            OPEN_VIEW => 0,
            _ => u64::read(&mut bytes).map_err(|_| "supply a view request identity")?,
        };
        match op {
            OPEN_PROJECTED_VIEW if id == 0 => Err("supply a nonzero projected open identity"),
            OPEN_VIEW | OPEN_PROJECTED_VIEW => {
                let opened = engine.open_for(grant, demand(bytes)?);
                if let Ok(receipt) = &opened {
                    self.active = std::num::NonZeroU64::new(receipt.lease).map(|lease| (id, lease));
                }
                packet(opened.map(Some))
            }
            MOVE_VIEW => packet(engine.move_to(id, demand(bytes)?)),
            CLOSE_VIEW | CANCEL_VIEW if bytes.is_empty() => {
                let lease = match self.active {
                    _ if op == CLOSE_VIEW => id,
                    Some((request, lease)) if id != 0 && request == id => lease.get(),
                    _ => return Ok(None),
                };
                engine.close(lease).map_err(|error| error.remedy())?;
                self.active = None;
                Ok(None)
            }
            RETURN_CREDIT => {
                let base = u64::read(&mut bytes).map_err(|_| "supply the presented revision")?;
                if !bytes.is_empty() {
                    return Err("remove trailing frame credit bytes");
                }
                packet(engine.return_credit(id, base))
            }
            _ => Err("supply a view request"),
        }
    }

    pub(crate) fn take(&self, engine: &mut Engine<'_, impl Store>) -> Answer {
        self.active.map_or(Ok(None), |(_, lease)| {
            packet(engine.take_receipt(lease.get()))
        })
    }
}

fn packet(outcome: Result<Option<Receipt>, Refusal>) -> Answer {
    match outcome {
        Ok(Some(receipt)) => encode(&SCHEMA, &receipt)
            .map(Some)
            .map_err(|_| "encode the view receipt"),
        Ok(None) => Ok(None),
        Err(error @ Refusal::OversizeDemand(_)) => encode(&SCHEMA, &error)
            .map(Some)
            .map_err(|_| "encode the view size refusal"),
        Err(error) => Err(error.remedy()),
    }
}
