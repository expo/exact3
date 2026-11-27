use super::{ffi, Failure, Generation, JsRealm, Limits, Realm, Refusal, SessionInputs, STACK};
use std::{cell::Cell, rc::Rc};

/// A same-process image tied to the address and lifetime of one native arena.
pub struct LocalCheckpoint {
    image: ffi::Image,
    owner: Rc<Cell<usize>>,
    bytes: usize,
    next_call: u64,
}
impl LocalCheckpoint {
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}
impl Drop for LocalCheckpoint {
    fn drop(&mut self) {
        self.owner.set(self.owner.get() - self.bytes);
    }
}

fn boundary() -> Refusal {
    Refusal::new(
        "CheckpointBoundary",
        "use a live arena with no pending calls or tasks",
    )
}

impl Realm {
    pub fn new_checkpoint_trial(limits: Limits, inputs: SessionInputs) -> Result<Self, Failure> {
        let engine = ffi::Engine::with_allocator(limits.heap_bytes, STACK, true)?;
        Ok(Self {
            engine: Some(engine),
            limits,
            inputs,
            loaded: false,
            next_call: 0,
            requests: Default::default(),
            shapes: Default::default(),
            answers: Default::default(),
            spent_before_retirement: 0,
            peak_before_retirement: 0,
            generation: Generation(1),
            checkpoint_owner: Some(Rc::new(Cell::new(0))),
        })
    }

    pub fn peak_bytes(&self) -> usize {
        self.engine
            .as_ref()
            .map_or(self.peak_before_retirement, ffi::Engine::peak)
    }

    fn check_boundary(&self) -> Result<(), Refusal> {
        if !self.loaded
            || self.is_retired()
            || !self.requests.is_empty()
            || !self.shapes.is_empty()
            || !self.answers.is_empty()
        {
            return Err(boundary());
        }
        Ok(())
    }

    pub fn local_checkpoint(&self) -> Result<LocalCheckpoint, Refusal> {
        self.check_boundary()?;
        let owner = self.checkpoint_owner.as_ref().ok_or_else(boundary)?;
        let engine = self.engine.as_ref().ok_or_else(boundary)?;
        let bytes = engine.image_size();
        if bytes == 0 {
            return Err(boundary());
        }
        let used = owner.get();
        if bytes > self.limits.snapshot_holder_bytes - used {
            return Err(Refusal::new(
                "SnapshotBudget",
                "raise the checkpoint-holder budget",
            ));
        }
        let image = engine
            .image()
            .ok_or_else(|| Refusal::new("SnapshotHeap", "free checkpoint memory"))?;
        owner.set(used + bytes);
        Ok(LocalCheckpoint {
            image,
            owner: owner.clone(),
            bytes,
            next_call: self.next_call,
        })
    }

    pub fn restore_local(&mut self, checkpoint: &LocalCheckpoint) -> Result<(), Refusal> {
        self.check_boundary()?;
        let owner = self.checkpoint_owner.as_ref().ok_or_else(boundary)?;
        if !Rc::ptr_eq(owner, &checkpoint.owner) {
            return Err(Refusal::new(
                "CheckpointOwner",
                "restore in the original arena",
            ));
        }
        let generation = self
            .generation
            .0
            .checked_add(1)
            .ok_or_else(|| Refusal::new("Generation", "open a fresh session"))?;
        let engine = self.engine.as_mut().ok_or_else(boundary)?;
        if engine.image_size() == 0 {
            return Err(boundary());
        }
        engine.restore(&checkpoint.image);
        self.next_call = checkpoint.next_call;
        self.generation = Generation(generation);
        Ok(())
    }
}
