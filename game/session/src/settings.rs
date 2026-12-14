//! Player-owned settings kept outside the world, its save and its hash.
use crate::{refusal, Bindings, Refusal, Session};

const MAGIC: &[u8; 9] = b"EXACT3PS\x01";

/// A bus volume in thousandths, independent of simulation state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub bus: u64,
    pub level: u16,
}

/// The bindings a player changed and bus volumes, restored before the first tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerSettings {
    bindings: Option<Bindings>,
    volumes: Vec<Volume>,
}

impl PlayerSettings {
    pub fn new(bindings: Option<Bindings>) -> Self {
        Self {
            bindings,
            volumes: vec![],
        }
    }

    pub fn bindings(&self) -> Option<&Bindings> {
        self.bindings.as_ref()
    }

    pub fn volumes(&self) -> &[Volume] {
        &self.volumes
    }

    pub fn set_volume(&mut self, bus: u64, level: u16) -> Result<(), Refusal> {
        if level > 1000 {
            return Err(refusal::volume_invalid(bus, level));
        }
        let at = self.volumes.partition_point(|old| old.bus < bus);
        if self.volumes.get(at).is_some_and(|old| old.bus == bus) {
            self.volumes[at].level = level;
        } else {
            self.volumes.insert(at, Volume { bus, level });
        }
        Ok(())
    }

    pub fn encode(&self) -> Vec<u8> {
        let text = self.bindings.as_ref().map(Bindings::to_text);
        let binding = text.as_deref().unwrap_or("").as_bytes();
        let mut bytes =
            Vec::with_capacity(MAGIC.len() + 10 + binding.len() + self.volumes.len() * 10);
        bytes.extend_from_slice(MAGIC);
        bytes.push(u8::from(text.is_some()));
        bytes.extend_from_slice(&(binding.len() as u32).to_le_bytes());
        bytes.extend_from_slice(binding);
        bytes.extend_from_slice(&(self.volumes.len() as u32).to_le_bytes());
        for volume in &self.volumes {
            bytes.extend_from_slice(&volume.bus.to_le_bytes());
            bytes.extend_from_slice(&volume.level.to_le_bytes());
        }
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refusal> {
        let bad = |why: &str| refusal::settings_invalid(why.into());
        if !bytes.starts_with(MAGIC) {
            return Err(bad("the header or version differs"));
        }
        let mut at = MAGIC.len();
        let take = |at: &mut usize, n: usize| -> Result<&[u8], Refusal> {
            let end = at.checked_add(n).ok_or_else(|| bad("a length overflows"))?;
            let found = bytes
                .get(*at..end)
                .ok_or_else(|| bad("the bytes end early"))?;
            *at = end;
            Ok(found)
        };
        let present = take(&mut at, 1)?[0];
        if present > 1 {
            return Err(bad("the bindings flag is neither zero nor one"));
        }
        let n = u32::from_le_bytes(take(&mut at, 4)?.try_into().unwrap()) as usize;
        let text =
            std::str::from_utf8(take(&mut at, n)?).map_err(|_| bad("bindings are not UTF-8"))?;
        let bindings = match present {
            0 if text.is_empty() => None,
            0 => return Err(bad("absent bindings have bytes")),
            _ => Some(Bindings::parse(text).map_err(|e| bad(&e.to_string()))?),
        };
        let count = u32::from_le_bytes(take(&mut at, 4)?.try_into().unwrap()) as usize;
        if count > bytes.len().saturating_sub(at) / 10 {
            return Err(bad("the volume count exceeds the bytes left"));
        }
        let mut settings = Self::new(bindings);
        for _ in 0..count {
            let bus = u64::from_le_bytes(take(&mut at, 8)?.try_into().unwrap());
            let level = u16::from_le_bytes(take(&mut at, 2)?.try_into().unwrap());
            settings.set_volume(bus, level)?;
        }
        if at != bytes.len() {
            return Err(bad("bytes follow the last volume"));
        }
        Ok(settings)
    }
}

impl<V: crate::ViewStorage> Session<V> {
    /// Restores player settings before input or a tick is admitted.
    pub fn restore_settings(&mut self, settings: PlayerSettings) -> Result<(), Refusal> {
        let PlayerSettings { bindings, volumes } = settings;
        if let Some(bindings) = bindings {
            match self.settings_bindings().is_some() {
                true => self.rebind(bindings)?,
                false => self.devices(bindings)?,
            }
        }
        self.volumes = volumes;
        Ok(())
    }

    /// Install the validated volumes alone, leaving active input rules untouched.
    pub fn restore_volumes(&mut self, settings: PlayerSettings) {
        self.volumes = settings.volumes;
    }

    /// Levels for a newly attached consumer, including settings restored at launch.
    pub fn volumes(&self) -> &[Volume] {
        &self.volumes
    }

    /// The current player settings, separate from the simulation.
    pub fn settings(&self) -> PlayerSettings {
        PlayerSettings {
            bindings: self.settings_bindings(),
            volumes: self.volumes.clone(),
        }
    }
}
