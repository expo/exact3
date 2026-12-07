// A served collection's store as the partition writer keeps it, for a host without one: an
// open answers the head, a replace holds its rows at the next head, and a read presents
// them in the collection's stored order (the store's position key), each located as the
// store locates it.
struct ServedPort {
    catalog: &'static exact_collection_api::Descriptor<'static>,
    head: u64,
    rows: Vec<exact_collection_api::Row>,
}

impl ServedPort {
    fn new(plan: &exact_plan::collection::CollectionPlan, app_id: &str) -> Self {
        let catalog = exact_engine_origin::descriptor(plan, app_id).unwrap();
        Self {
            catalog: Box::leak(Box::new(catalog)),
            head: 0,
            rows: Vec::new(),
        }
    }

    fn answer(
        &mut self,
        op: exact_collection_door::CollectionOp,
    ) -> exact_collection_door::CollectionReply {
        use exact_collection_api::origin::{OriginHead, OriginWindow};
        use exact_collection_api::{Identity, Located, Presented};
        use exact_collection_door::{CollectionOp, CollectionReply};
        let head = |seq| OriginHead { seq, last_op: None };
        match op {
            CollectionOp::Open { .. } => CollectionReply::Opened(Ok(head(self.head))),
            CollectionOp::Replace { rows } => {
                self.head += 1;
                self.rows = rows;
                CollectionReply::Replaced(Ok(head(self.head)))
            }
            CollectionOp::Read { limit, .. } => {
                let collection = &self.catalog.collections[0];
                let mut located: Vec<_> = (self.rows.iter())
                    .map(|row| {
                        let position = collection.position(row).unwrap();
                        let order = collection.position_key(&position).unwrap();
                        let identity = Identity {
                            collection: collection.id,
                            key: position.key.clone(),
                        };
                        let at = Located { identity, position };
                        (
                            order,
                            Presented {
                                at,
                                row: row.clone(),
                            },
                        )
                    })
                    .collect();
                located.sort_by(|a, b| a.0.cmp(&b.0));
                let rows = located.into_iter().take(limit).map(|(_, row)| row);
                let window = OriginWindow {
                    head: head(self.head),
                    rows: rows.collect(),
                };
                CollectionReply::Read(Ok(window))
            }
            CollectionOp::Edit(_) | CollectionOp::CommitPage(_) => {
                panic!("a served collection takes no edit, and a flat one no page")
            }
        }
    }
}
