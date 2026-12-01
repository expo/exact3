use exact_sync_api::{
    Batch, Core, Edit, Handle, Head, Installation, Intent, Kept, Limits, NotInstalled, NotSaved,
    Poll, RowChanges, Saved, Start, Stored, ViewRow, Write, WrongPeer,
};

use crate::{
    ReferenceClient, notes,
    wire::{self, Kind, Reply, extend_chain, put_bytes, start_chain},
};

impl Core for ReferenceClient {
    fn open(stored: &Stored, incarnation: u64) -> Result<(), WrongPeer> {
        if stored
            .head
            .as_ref()
            .is_some_and(|h| h.incarnation != incarnation)
        {
            return Err(WrongPeer);
        }
        Ok(())
    }

    fn certify(
        stored: &Stored,
        durable: bool,
        incarnation: u64,
        installation: Installation,
        _limits: Limits,
    ) -> Result<(u64, Option<Batch>), WrongPeer> {
        <Self as Core>::open(stored, incarnation)?;
        let batch = match &stored.head {
            Some(_) if durable => None,
            Some(_) => Some(Batch {
                strict: true,
                head: stored.head_for_strict_batch(),
                ..Batch::default()
            }),
            None => Some(Batch {
                strict: true,
                head: Some(Head {
                    incarnation,
                    installation,
                    last_saved: 0,
                    frontier: 0,
                    strict_frontier: 0,
                    frontier_chain: start_chain(installation, incarnation),
                }),
                ..Batch::default()
            }),
        };
        Ok((stored.last_saved(), batch))
    }

    fn act(
        stored: &Stored,
        intent: &Intent,
        edits: &[Edit],
        limits: Limits,
    ) -> Result<(Batch, Saved), NotSaved> {
        let mut head = stored.head.clone().expect("certified store has a head");
        let number = head.last_saved.checked_add(1).ok_or(NotSaved::Full)?;
        let (operation, key) = notes::encode_saved(intent).ok_or(NotSaved::NotAnOperation)?;
        if stored.pending.len() + stored.kept.len() >= usize::from(limits.pending) {
            return Err(NotSaved::Full);
        }

        let handle = Handle {
            installation: head.installation,
            number,
        };
        head.last_saved = number;
        head.strict_frontier = head.frontier;
        let batch = Batch {
            strict: true,
            head: Some(head),
            pending: [(number, Some(operation))].into(),
            device_only: edits.to_vec(),
            ..Batch::default()
        };
        Ok((batch, (handle, key)))
    }

    fn poll(stored: &Stored, handle: Handle) -> Poll {
        let head = stored.head.as_ref().expect("certified store has a head");
        let number = handle.number;
        if handle.installation != head.installation {
            Poll::NotThisStores
        } else if number == 0 || number > head.last_saved {
            Poll::NotSaved
        } else if number > head.frontier {
            Poll::Pending
        } else if let Some(refusal) = stored.kept.get(&number) {
            Poll::Refused(refusal.reason)
        } else {
            Poll::Settled
        }
    }

    fn writes(stored: &Stored) -> Vec<Write> {
        let installation = stored
            .head
            .as_ref()
            .expect("certified store has a head")
            .installation;
        let kept = stored.kept.iter().map(|(&number, refusal)| Write {
            handle: Handle {
                installation,
                number,
            },
            refused: Some(refusal.reason),
            operation: refusal.operation.clone(),
        });
        let pending = stored.pending.iter().map(|(&number, operation)| Write {
            handle: Handle {
                installation,
                number,
            },
            refused: None,
            operation: operation.clone(),
        });
        kept.chain(pending).collect()
    }

    fn dismiss(stored: &Stored, handle: Handle, edits: &[Edit]) -> Option<Batch> {
        let head = stored.head.as_ref().expect("certified store has a head");
        if handle.installation != head.installation || !stored.kept.contains_key(&handle.number) {
            return None;
        }
        Some(Batch {
            strict: true,
            head: stored.head_for_strict_batch(),
            kept: [(handle.number, None)].into(),
            device_only: edits.to_vec(),
            ..Batch::default()
        })
    }

    fn window(stored: &Stored, limits: Limits) -> Vec<ViewRow> {
        let mut rows = stored.confirmed.clone();
        for operation in stored.pending.values() {
            let Ok(()) = notes::lay(&mut rows, operation, limits.rows);
        }
        rows.into_iter()
            .map(|(key, row)| ViewRow {
                pending: stored.confirmed.get(&key) != Some(&row),
                key,
                row,
            })
            .collect()
    }

    fn read(stored: &Stored, start: Start<'_>, limit: usize, limits: Limits) -> Vec<ViewRow> {
        let Ok(rows) = crate::read(&stored.confirmed, &stored.pending, start, limit, limits);
        rows
    }

    fn request(stored: &Stored, limits: Limits) -> Vec<u8> {
        let head = stored.head.as_ref().expect("certified store has a head");
        let Some(first) = head.frontier.checked_add(1) else {
            return Vec::new();
        };

        let limit = usize::from(limits.run);
        let run = stored.pending.values().take(limit);
        let count = stored.pending.len().min(limit) as u16;
        let mut bytes = vec![1];
        bytes.extend_from_slice(&head.incarnation.to_be_bytes());
        bytes.extend_from_slice(&head.installation);
        bytes.extend_from_slice(&stored.position.to_be_bytes());
        bytes.extend_from_slice(&head.strict_frontier.to_be_bytes());
        bytes.extend_from_slice(&first.to_be_bytes());
        let chain_offset = bytes.len();
        bytes.extend_from_slice(&head.frontier_chain);
        bytes.extend_from_slice(&count.to_be_bytes());
        let mut chain = head.frontier_chain;
        for operation in run {
            chain = extend_chain(chain, operation);
            put_bytes(&mut bytes, operation);
        }
        bytes[chain_offset..chain_offset + chain.len()].copy_from_slice(&chain);
        bytes
    }

    fn install(stored: &Stored, reply: &[u8], limits: Limits) -> Result<Batch, NotInstalled> {
        use NotInstalled::*;

        let mut head = stored.head.clone().expect("certified store has a head");
        let response = match wire::reply(reply, limits) {
            Some(Reply::Refusal(reason)) => return Err(RefusedByServer(reason)),
            None => return Err(NotAReply),
            Some(Reply::Response(response)) => response,
        };
        if response.installation != head.installation {
            return Err(NotAReply);
        }
        if response.incarnation != head.incarnation {
            return Err(WrongPeer);
        }
        if matches!(response.kind, Kind::Gap | Kind::Mismatch)
            || response.frontier > head.last_saved
            || response.acknowledged > head.frontier
        {
            return Err(CopiedStore);
        }
        if response.kind == Kind::Stale || response.position <= stored.position {
            return Err(NothingNew);
        }
        if (response.kind == Kind::Changes && response.base > stored.position)
            || response.frontier < head.frontier
        {
            return Err(NotAReply);
        }
        // Sorted, distinct outcomes in this interval must cover every number.
        let outcomes = response
            .outcomes
            .into_iter()
            .filter(|&(number, _)| number > head.frontier && number <= response.frontier);
        if outcomes.clone().count() as u64 != response.frontier - head.frontier {
            return Err(NotAReply);
        }

        let mut chain = head.frontier_chain;
        let mut batch = Batch::default();
        for (number, refusal) in outcomes {
            let operation = stored.pending.get(&number).ok_or(NotAReply)?;
            chain = extend_chain(chain, operation);
            batch.pending.insert(number, None);
            if let Some(reason) = refusal {
                batch.kept.insert(
                    number,
                    Some(Kept {
                        operation: operation.clone(),
                        reason,
                    }),
                );
            }
        }
        if chain != response.chain {
            return Err(NotAReply);
        }

        batch.confirmed = if response.kind == Kind::Whole {
            RowChanges::Replace(
                response
                    .images
                    .into_iter()
                    .filter_map(|change| Some((change.key.to_vec(), change.row?.to_vec())))
                    .collect(),
            )
        } else {
            let mut count = stored.confirmed.len();
            let mut edits = Vec::new();
            for change in response.images {
                match (
                    stored.confirmed.contains_key(change.key),
                    change.row.is_some(),
                ) {
                    (false, true) => count += 1,
                    (true, false) => count -= 1,
                    _ => {}
                }
                edits.push(Edit {
                    key: change.key.to_vec(),
                    value: change.row.map(<[u8]>::to_vec),
                });
            }
            if count > usize::from(limits.rows) {
                return Err(NotAReply);
            }
            RowChanges::Edit(edits)
        };
        batch.position = Some((stored.position, response.position));
        head.frontier = response.frontier;
        head.frontier_chain = chain;
        batch.strict = !batch.kept.is_empty();
        if batch.strict {
            head.strict_frontier = head.frontier;
        }
        batch.head = Some(head);
        Ok(batch)
    }
}
