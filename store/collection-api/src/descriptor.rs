use crate::wire::canonical;
use crate::*;
use exact_store_api::MAX_KEY_BYTES;

/// Collection prefix, family, order ID and generation or coverage version.
#[doc(hidden)]
pub const ORDER_KEY_OVERHEAD: usize = 6 + 1 + 4 + 8;
pub(super) const ORDER_BODY_BYTES: usize = MAX_KEY_BYTES - ORDER_KEY_OVERHEAD;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Holding {
    Resident,
    Windowed,
    Scoped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scalar {
    Unsigned,
    Signed,
    Number,
    Boolean,
    Text,
    Bytes,
}

/// Descriptor field order assigns value slots. Projections name field numbers.
pub struct Field {
    pub number: u32,
    pub scalar: Scalar,
    pub nullable: bool,
    /// `APART` keeps a Text or Bytes field under its own key, put only when its bytes change.
    pub apart: Option<Apart>,
}

pub struct Projection {
    pub field: u32,
    pub descending: bool,
}

pub struct Source<'a> {
    pub id: SourceId,
    pub collections: &'a [CollectionId],
}

pub struct Collection<'a> {
    pub id: CollectionId,
    pub holding: Holding,
    pub shape: u32,
    pub version: u32,
    pub fields: &'a [Field],
    pub primary: &'a [u32],
    pub order: &'a [Projection],
    pub prefix_len: usize,
}

#[derive(Default)]
pub struct Descriptor<'a> {
    pub sources: &'a [Source<'a>],
    pub collections: &'a [Collection<'a>],
}

impl Descriptor<'_> {
    pub fn collection(&self, id: CollectionId) -> Result<&Collection<'_>, Invalid> {
        self.collections
            .iter()
            .find(|row| row.id == id)
            .ok_or(Invalid::Collection)
    }

    pub fn bound(&self, source: SourceId, id: CollectionId) -> Result<&Collection<'_>, Invalid> {
        let source = self
            .sources
            .iter()
            .find(|row| row.id == source)
            .ok_or(Invalid::Source)?;
        require(source.collections.contains(&id), Invalid::Collection)?;
        self.collection(id)
    }
}

impl Collection<'_> {
    pub(super) fn slot(&self, number: u32) -> Result<usize, Invalid> {
        self.fields
            .iter()
            .position(|field| field.number == number)
            .ok_or(Invalid::Projection)
    }

    pub fn position(&self, row: &Row) -> Result<Position, Invalid> {
        require(
            (row.shape, row.version) == (self.shape, self.version),
            Invalid::Shape,
        )?;
        if row.fields.len() != self.fields.len()
            || self.primary.is_empty()
            || self.prefix_len > self.order.len()
        {
            return Err(Invalid::Projection);
        }
        for (value, field) in row.fields.iter().zip(self.fields) {
            if value != &Value::Null || !field.nullable {
                field.check(value)?;
            }
        }
        let project = |number| {
            let index = self.slot(number)?;
            require(!self.fields[index].nullable, Invalid::Projection)?;
            let value = &row.fields[index];
            // Even without escapes, a component this wide cannot be part of a stored position.
            let raw = match value {
                Value::Text(text) => text.len(),
                Value::Bytes(bytes) => bytes.len(),
                _ => 0,
            };
            require(raw <= ORDER_BODY_BYTES, Invalid::Length)?;
            Ok(value.clone())
        };
        let order = self.order.iter().map(|p| project(p.field));
        let key = self.primary.iter().copied().map(project);
        Ok(Position {
            order: order.collect::<Result<_, _>>()?,
            key: key.collect::<Result<_, _>>()?,
        })
    }

    /// Check a `set`'s named fields (LLP 1203.001 §3) as a put's fields are checked: each
    /// names a field of the shape by its number, ascending and once, never the key's field,
    /// and at least one is named.
    pub fn check_set(&self, fields: &[(u32, Value)]) -> Result<(), Invalid> {
        let ascending = fields.windows(2).all(|pair| pair[0].0 < pair[1].0);
        require(!fields.is_empty() && ascending, Invalid::Projection)?;
        for (number, value) in fields {
            require(!self.primary.contains(number), Invalid::Projection)?;
            let field = &self.fields[self.slot(*number)?];
            if value != &Value::Null || !field.nullable {
                field.check(value)?;
            }
        }
        Ok(())
    }

    /// Put a checked `set`'s named fields into `row`; the others stay.
    pub fn merge(&self, row: &mut Row, fields: Vec<(u32, Value)>) -> Result<(), Invalid> {
        for (number, value) in fields {
            let slot = self.slot(number)?;
            *row.fields.get_mut(slot).ok_or(Invalid::Projection)? = value;
        }
        Ok(())
    }

    pub fn key(&self, key: &[Value]) -> Result<Vec<u8>, Invalid> {
        // The primary family takes seven bytes. A field stored apart adds its number.
        let apart = self.fields.iter().any(|field| field.apart.is_some());
        self.key_with_limit(key, MAX_KEY_BYTES - 7 - 4 * usize::from(apart))
    }

    /// Encodes a primary key within the supplied component budget.
    pub fn key_with_limit(&self, key: &[Value], limit: usize) -> Result<Vec<u8>, Invalid> {
        require(!self.primary.is_empty(), Invalid::Projection)?;
        self.components(
            key,
            self.primary.iter().map(|&field| (field, false)),
            limit.min(MAX_KEY_BYTES),
        )
    }

    pub fn prefix_key(&self, prefix: &[Value]) -> Result<Vec<u8>, Invalid> {
        let projections = self
            .order
            .get(..self.prefix_len)
            .ok_or(Invalid::Projection)?;
        // The shortest cut is a single discriminator.
        self.components(prefix, order(projections), ORDER_BODY_BYTES - 1)
    }

    /// A stored order key places the order prefix and generation before these position bytes.
    pub fn position_key(&self, position: &Position) -> Result<Vec<u8>, Invalid> {
        let prefix = position
            .order
            .get(..self.prefix_len)
            .ok_or(Invalid::Projection)?;
        let prefix = self.prefix_key(prefix)?;
        self.position_bytes(position, 1, ORDER_BODY_BYTES - prefix.len())
    }

    fn position_bytes(
        &self,
        position: &Position,
        discriminator: u8,
        limit: usize,
    ) -> Result<Vec<u8>, Invalid> {
        let suffix = position
            .order
            .get(self.prefix_len..)
            .ok_or(Invalid::Projection)?;
        let limit = limit.checked_sub(2).ok_or(Invalid::Length)?;
        let mut bytes = vec![1];
        let order = self.components(suffix, order(&self.order[self.prefix_len..]), limit)?;
        let key = self.key_with_limit(&position.key, limit - order.len())?;
        bytes.extend(order);
        bytes.extend(key);
        bytes.push(discriminator);
        Ok(bytes)
    }

    pub fn cut_key(&self, prefix: &[Value], cut: &Cut) -> Result<Vec<u8>, Invalid> {
        let limit = ORDER_BODY_BYTES - self.prefix_key(prefix)?.len();
        match cut {
            Cut::Low => Ok(vec![0]),
            Cut::High => Ok(vec![2]),
            Cut::Before(position) | Cut::After(position) => {
                require(position.order.starts_with(prefix), Invalid::Projection)?;
                self.position_bytes(
                    position,
                    if matches!(cut, Cut::After(_)) { 2 } else { 0 },
                    limit,
                )
            }
        }
    }

    pub fn span(&self, span: &Span) -> Result<(), Invalid> {
        self.span_keys(span).map(drop)
    }

    pub(super) fn span_keys(&self, span: &Span) -> Result<(Vec<u8>, Vec<u8>), Invalid> {
        let lo = self.cut_key(&span.prefix, &span.lo)?;
        let hi = self.cut_key(&span.prefix, &span.hi)?;
        require(lo < hi, Invalid::Span)?;
        Ok((lo, hi))
    }

    fn components(
        &self,
        values: &[Value],
        fields: impl ExactSizeIterator<Item = (u32, bool)>,
        limit: usize,
    ) -> Result<Vec<u8>, Invalid> {
        require(values.len() == fields.len(), Invalid::Projection)?;
        let mut widths = values.iter().map(|value| match value {
            Value::Text(text) => text.len() + 2,
            Value::Bytes(bytes) => bytes.len() + 2,
            Value::Unsigned(_) | Value::Signed(_) | Value::Number(_) => 8,
            Value::Boolean(_) => 1,
            Value::Null => 0,
        });
        require(
            widths.try_fold(limit, usize::checked_sub).is_some(),
            Invalid::Length,
        )?;
        let mut bytes = Vec::new();
        for (value, (number, descending)) in values.iter().zip(fields) {
            let field = &self.fields[self.slot(number)?];
            require(!field.nullable, Invalid::Projection)?;
            field.check(value)?;
            let encoded = component(value, limit - bytes.len())?;
            bytes.extend(
                encoded
                    .into_iter()
                    .map(|byte| if descending { !byte } else { byte }),
            );
        }
        Ok(bytes)
    }
}

fn order(fields: &[Projection]) -> impl ExactSizeIterator<Item = (u32, bool)> + '_ {
    fields.iter().map(|p| (p.field, p.descending))
}

impl Field {
    /// Whether `value` may stand in this field: it has the field's scalar, and a
    /// number is one the wire can carry.
    pub fn check(&self, value: &Value) -> Result<(), Invalid> {
        let scalar = match value {
            Value::Null => return Err(Invalid::Projection),
            Value::Unsigned(_) => Scalar::Unsigned,
            Value::Signed(_) => Scalar::Signed,
            Value::Number(n) => {
                canonical(*n)?;
                Scalar::Number
            }
            Value::Boolean(_) => Scalar::Boolean,
            Value::Text(_) => Scalar::Text,
            Value::Bytes(_) => Scalar::Bytes,
        };
        require(scalar == self.scalar, Invalid::Projection)
    }
}

pub fn order_component(value: &Value) -> Result<Vec<u8>, Invalid> {
    component(value, MAX_KEY_BYTES)
}

fn component(value: &Value, limit: usize) -> Result<Vec<u8>, Invalid> {
    const SIGN: u64 = 1 << 63;
    let fixed = |bytes: [u8; 8]| {
        require(limit >= bytes.len(), Invalid::Length)?;
        Ok(bytes.into())
    };
    match value {
        Value::Null => Err(Invalid::Projection),
        Value::Unsigned(n) => fixed(n.to_be_bytes()),
        Value::Signed(n) => fixed(((*n as u64) ^ SIGN).to_be_bytes()),
        Value::Number(n) => {
            let bits = canonical(*n)?.to_bits();
            fixed((if bits & SIGN == 0 { bits ^ SIGN } else { !bits }).to_be_bytes())
        }
        Value::Boolean(bit) => {
            require(limit >= 1, Invalid::Length)?;
            Ok(vec![u8::from(*bit)])
        }
        Value::Text(text) => escaped(text.as_bytes(), limit),
        Value::Bytes(bytes) => escaped(bytes, limit),
    }
}

fn escaped(bytes: &[u8], limit: usize) -> Result<Vec<u8>, Invalid> {
    let extra = limit
        .checked_sub(2)
        .and_then(|limit| limit.checked_sub(bytes.len()))
        .ok_or(Invalid::Length)?;
    if bytes.len() <= extra {
        let mut key = Vec::new();
        escape(bytes, |byte| {
            key.push(byte);
            Some(())
        })
        .ok_or(Invalid::Length)?;
        return Ok(key);
    }
    escape_tight(bytes, limit)
}

#[cold]
fn escape_tight(bytes: &[u8], limit: usize) -> Result<Vec<u8>, Invalid> {
    // Close to the limit, stage at most one component and allocate only on success.
    let mut scratch = [0; MAX_KEY_BYTES];
    let mut room = scratch[..limit].iter_mut();
    escape(bytes, |byte| {
        *room.next()? = byte;
        Some(())
    })
    .ok_or(Invalid::Length)?;
    let written = limit - room.len();
    Ok(scratch[..written].to_vec())
}

#[inline]
pub(super) fn escape(bytes: &[u8], mut push: impl FnMut(u8) -> Option<()>) -> Option<()> {
    for &byte in bytes {
        push(byte)?;
        if byte == 0 {
            push(255)?;
        }
    }
    push(0)?;
    push(0)
}
