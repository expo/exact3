use crate::ordered::{Map, Set};
use crate::{CollectionId, Descriptor, Holding, Refusal, SourceId};
use std::fmt;

/// An engine opening error identifies the declaration or store to correct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescriptorError {
    DuplicateSource(SourceId),
    DuplicateCollection(CollectionId),
    DuplicateField(CollectionId, u32),
    MissingField(CollectionId, u32),
    NullableProjection(CollectionId, u32),
    ApartField(CollectionId, u32),
    ApartCount(CollectionId),
    EmptyPrimary(CollectionId),
    InvalidPrefix(CollectionId),
    UnknownCollection(SourceId, CollectionId),
    DuplicateOwner(CollectionId, SourceId, SourceId),
    MissingOwner(CollectionId),
    OwnershipChanged(CollectionId),
    OpenStore(CollectionId, Refusal),
    PagedOwnershipChanged(CollectionId),
    PagedSourceOwnershipChanged(SourceId),
    OpenSource(SourceId, Refusal),
}

impl fmt::Display for DescriptorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::DuplicateSource(id) => write!(f, "declare source {id} once"),
            Self::DuplicateCollection(id) => write!(f, "declare collection {id} once"),
            Self::DuplicateField(id, field) => {
                write!(f, "declare field {field} once in collection {id}")
            }
            Self::MissingField(id, field) => {
                write!(f, "declare projected field {field} in collection {id}")
            }
            Self::NullableProjection(id, field) => write!(
                f,
                "use a non-null projection for field {field} in collection {id}"
            ),
            Self::ApartField(id, field) => write!(
                f,
                "store only a Text or Bytes field outside the key and order apart, not field {field} in collection {id}"
            ),
            Self::ApartCount(id) => {
                write!(f, "store at most one field apart in collection {id}")
            }
            Self::EmptyPrimary(id) => write!(f, "declare a primary key for collection {id}"),
            Self::InvalidPrefix(id) => {
                write!(f, "fit the prefix inside the order for collection {id}")
            }
            Self::UnknownCollection(source, id) => {
                write!(f, "declare collection {id} listed by source {source}")
            }
            Self::DuplicateOwner(id, first, second) => write!(
                f,
                "list collection {id} once across sources {first} and {second}"
            ),
            Self::MissingOwner(id) => write!(f, "assign a source to collection {id}"),
            Self::OwnershipChanged(id) => write!(
                f,
                "collection {id} has conflicting local or sourced ownership. Change the declaration to match the store. Nothing was written."
            ),
            Self::PagedOwnershipChanged(id) => {
                write!(f, "migrate collection {id} before changing its paged ownership or declaration")
            }
            Self::PagedSourceOwnershipChanged(id) => {
                write!(f, "migrate source {id} before changing its paged ownership")
            }
            Self::OpenSource(id, refusal) => {
                write!(f, "source {id} open failed ({})", refusal.remedy())
            }
            Self::OpenStore(id, refusal) => {
                write!(f, "collection {id} open failed ({})", refusal.remedy())
            }
        }
    }
}

impl std::error::Error for DescriptorError {}

impl Descriptor<'_> {
    pub fn validate(&self) -> Result<(), DescriptorError> {
        self.validate_owners(false)
    }

    /// Native owners can keep resident collections outside all sources.
    pub fn validate_with_local_collections(&self) -> Result<(), DescriptorError> {
        self.validate_owners(true)
    }

    fn validate_owners(&self, allow_local: bool) -> Result<(), DescriptorError> {
        use DescriptorError::*;

        let mut collections = Set::new();
        for collection in self.collections {
            let id = collection.id;
            if !collections.add(id) {
                return Err(DuplicateCollection(id));
            }
            let mut fields = Map::new();
            for field in collection.fields {
                if fields.insert(field.number, field.nullable).is_some() {
                    return Err(DuplicateField(id, field.number));
                }
            }
            if collection.primary.is_empty() {
                return Err(EmptyPrimary(id));
            }
            if collection.prefix_len > collection.order.len() {
                return Err(InvalidPrefix(id));
            }
            for number in collection
                .primary
                .iter()
                .copied()
                .chain(collection.order.iter().map(|p| p.field))
            {
                match fields.get(&number) {
                    None => return Err(MissingField(id, number)),
                    Some(true) => return Err(NullableProjection(id, number)),
                    Some(false) => {}
                }
            }
        }
        let marks = self.collections.iter().flat_map(|c| c.fields);
        if let Some(mark) = marks.filter_map(|field| field.apart.as_ref()).next() {
            (mark.validate)(self)?;
        }

        let mut sources = Set::new();
        let mut owners = Map::new();
        for source in self.sources {
            if !sources.add(source.id) {
                return Err(DuplicateSource(source.id));
            }
            for &id in source.collections {
                if !collections.contains(&id) {
                    return Err(UnknownCollection(source.id, id));
                }
                if let Some(first) = owners.insert(id, source.id) {
                    return Err(DuplicateOwner(id, first, source.id));
                }
            }
        }
        if let Some(id) = self
            .collections
            .iter()
            .filter(|c| !(allow_local && c.holding == Holding::Resident))
            .map(|c| c.id)
            .filter(|id| !owners.contains(id))
            .min()
        {
            return Err(MissingOwner(id));
        }
        Ok(())
    }
}
