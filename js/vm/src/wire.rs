use exact_js_vm_api::Refusal;
pub(crate) type Checked<T> = Result<T, Refusal>;
pub(crate) fn invalid(message: &str) -> Refusal {
    Refusal::new("InvalidEncoding", message)
}
pub(crate) struct Reader<'a>(pub &'a [u8]);
impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Checked<&'a [u8]> {
        let (v, rest) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| invalid("truncated field"))?;
        self.0 = rest;
        Ok(v)
    }
    pub fn array<const N: usize>(&mut self) -> Checked<[u8; N]> {
        Ok(self.take(N)?.try_into().unwrap())
    }
    pub fn byte(&mut self) -> Checked<u8> {
        Ok(self.array::<1>()?[0])
    }
    pub fn word(&mut self) -> Checked<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    pub fn long(&mut self) -> Checked<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    pub fn blob(&mut self) -> Checked<&'a [u8]> {
        let n = self.word()?;
        self.take(n as usize)
    }
    pub fn text(&mut self) -> Checked<String> {
        String::from_utf8(self.blob()?.to_vec()).map_err(|_| invalid("invalid UTF-8 name"))
    }
    pub fn end(&self) -> Checked<()> {
        require(self.0.is_empty(), "trailing bytes")
    }
}
pub(crate) fn require(ok: bool, why: &str) -> Checked<()> {
    if ok {
        Ok(())
    } else {
        Err(invalid(why))
    }
}
pub(crate) trait WriteWire {
    fn word(&mut self, n: u32);
    fn long(&mut self, n: u64);
    fn blob(&mut self, b: &[u8]);
}
impl WriteWire for Vec<u8> {
    fn word(&mut self, n: u32) {
        self.extend(n.to_le_bytes())
    }
    fn long(&mut self, n: u64) {
        self.extend(n.to_le_bytes())
    }
    fn blob(&mut self, b: &[u8]) {
        self.word(b.len() as u32);
        self.extend_from_slice(b)
    }
}
