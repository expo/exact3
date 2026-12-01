pub struct Baked {
    pub catalogue: Vec<u8>,
    pub records: Vec<(u64, Vec<u8>)>,
}

#[cfg(target_arch = "wasm32")]
pub fn read(data: &[u8]) -> Baked {
    let n = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
    let catalogue = data[4..4 + n].to_vec();
    let mut at = 4 + n;
    let mut records = Vec::new();
    while at < data.len() {
        let digest = u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        let n = u32::from_le_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
        records.push((digest, data[at + 12..at + 12 + n].to_vec()));
        at += 12 + n;
    }
    Baked { catalogue, records }
}
