use crate::model::refuse;
use crate::*;
use alloc::collections::BTreeMap;
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

fn has_fragment(v: &Location) -> bool {
    v.fragment.is_some() || v.outlets.values().any(has_fragment)
}

impl Location {
    /// Versioned value storage, independent of the URL spelling and visit history.
    /// Emits `ELV\x01` when no location carries a fragment (preserving v1 bytes) and
    /// `ELV\x02` when any location carries a fragment.
    pub fn serialize(&self, routes: &Routes) -> Result<Vec<u8>, Refusal> {
        routes.validate(self)?;
        let v2 = has_fragment(self);
        let mut bytes = if v2 {
            b"ELV\x02".to_vec()
        } else {
            b"ELV\x01".to_vec()
        };
        write_location(self, v2, &mut bytes);
        Ok(bytes)
    }
}
impl Routes<'_> {
    pub fn restore(&self, bytes: &[u8]) -> Result<Location, Refusal> {
        let mut reader = Reader {
            bytes,
            pos: 0,
            nodes: 0,
            v2: false,
        };
        match reader.take(4)? {
            b"ELV\x01" => reader.v2 = false,
            b"ELV\x02" => reader.v2 = true,
            _ => return Err(invalid()),
        }
        let value = reader.location(0)?;
        if reader.pos != bytes.len() {
            return Err(invalid());
        }
        self.validate(&value)?;
        Ok(value)
    }
}
fn invalid() -> Refusal {
    refuse(
        Reason::Syntax,
        "stored location",
        "restore an intact version-1 or version-2 location value that checks against the current table",
    )
}
fn write_text(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len() as u64).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}
fn write_destination(d: &Destination, out: &mut Vec<u8>) {
    write_text(d.route(), out);
    out.extend_from_slice(&(d.params.len() as u64).to_le_bytes());
    for (k, v) in &d.params {
        write_text(k, out);
        match v {
            Parameter::Text(s) => {
                out.push(0);
                write_text(s, out);
            }
            Parameter::Uint(n) => {
                out.push(1);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Parameter::Bool(b) => {
                out.push(2);
                out.push(u8::from(*b));
            }
            Parameter::SafeUint(n) => {
                out.push(3);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Parameter::SafeInt(n) => {
                out.push(4);
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
    }
}
fn write_location(v: &Location, v2: bool, out: &mut Vec<u8>) {
    write_destination(&v.destination, out);
    out.push(u8::from(v.context.is_some()));
    if let Some(c) = &v.context {
        write_destination(c, out);
    }
    out.extend_from_slice(&(v.outlets.len() as u64).to_le_bytes());
    for (name, child) in &v.outlets {
        write_text(name, out);
        write_location(child, v2, out);
    }
    if v2 {
        out.push(u8::from(v.fragment.is_some()));
        if let Some(f) = &v.fragment {
            write_text(f, out);
        }
    }
}
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    nodes: usize,
    v2: bool,
}
impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Refusal> {
        let end = self.pos.checked_add(n).ok_or_else(invalid)?;
        let slice = self.bytes.get(self.pos..end).ok_or_else(invalid)?;
        self.pos = end;
        Ok(slice)
    }
    fn byte(&mut self) -> Result<u8, Refusal> {
        Ok(self.take(1)?[0])
    }
    fn number(&mut self) -> Result<u64, Refusal> {
        let bytes = self.take(8)?.try_into().map_err(|_| invalid())?;
        Ok(u64::from_le_bytes(bytes))
    }
    fn count(&mut self) -> Result<usize, Refusal> {
        let count = usize::try_from(self.number()?).map_err(|_| invalid())?;
        if count > self.bytes.len().saturating_sub(self.pos) {
            return Err(invalid());
        }
        Ok(count)
    }
    fn text(&mut self) -> Result<String, Refusal> {
        let len = self.count()?;
        String::from_utf8(self.take(len)?.to_vec()).map_err(|_| invalid())
    }
    fn destination(&mut self) -> Result<Destination, Refusal> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(refuse(
                Reason::Limit,
                "stored destinations",
                "store at most 64 destinations",
            ));
        }
        let route = self.text()?;
        let mut params = BTreeMap::new();
        for _ in 0..self.count()? {
            let name = self.text()?;
            let value = match self.byte()? {
                0 => Parameter::Text(self.text()?),
                1 => Parameter::Uint(self.number()?),
                2 => Parameter::Bool(match self.byte()? {
                    0 => false,
                    1 => true,
                    _ => return Err(invalid()),
                }),
                3 => Parameter::SafeUint(self.number()?),
                4 => Parameter::SafeInt(i64::from_le_bytes(
                    self.take(8)?.try_into().map_err(|_| invalid())?,
                )),
                _ => return Err(invalid()),
            };
            if params.insert(name, value).is_some() {
                return Err(invalid());
            }
        }
        Ok(Destination { route, params })
    }
    fn location(&mut self, depth: usize) -> Result<Location, Refusal> {
        if depth >= MAX_DEPTH {
            return Err(refuse(
                Reason::Limit,
                "stored nesting",
                "store fewer than 8 nested levels",
            ));
        }
        let destination = self.destination()?;
        let context = match self.byte()? {
            0 => None,
            1 => Some(self.destination()?),
            _ => return Err(invalid()),
        };
        let mut outlets = BTreeMap::new();
        for _ in 0..self.count()? {
            let name = self.text()?;
            let child = self.location(depth + 1)?;
            if outlets.insert(name, child).is_some() {
                return Err(invalid());
            }
        }
        let fragment = if self.v2 {
            match self.byte()? {
                0 => None,
                1 => {
                    let raw = self.text()?;
                    let encoded = crate::url::encode_fragment(&raw);
                    if encoded.is_empty() || encoded != raw {
                        return Err(invalid());
                    }
                    Some(raw)
                }
                _ => return Err(invalid()),
            }
        } else {
            None
        };
        Ok(Location {
            destination,
            context,
            outlets,
            fragment,
        })
    }
}
