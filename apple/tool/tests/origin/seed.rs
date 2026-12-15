use exact_apple_tool::{root, Result};
use exact_collection_api::{CollectionId, Cut, Row, Value};
use exact_collection_door::{
    collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply,
    OperationId, OriginHead, OriginWindow, Write,
};
use exact_engine_origin::{descriptor, shape_id, CollectionLinks};
use exact_partition_writer::{Answer, Partition, Posted, ProjectedOrigin, Step, Writer};
use exact_store_file_host::{collection_partition, NativeDirectory};
use std::path::Path;

pub fn rows(path: &Path, count: usize) -> Result<()> {
    write_rows(path, count, &notebook()?)
}

pub fn default_rows(path: &Path) -> Result<contract::CompiledCollection> {
    let source = root().join("apple/tool/tests/origin/default-order/app.contract");
    let compiled =
        contract::compile_path_collection_mapped(&source).map_err(|error| error.to_string())?;
    write_rows(path, 1, &compiled)?;
    Ok(compiled)
}

fn write_rows(path: &Path, count: usize, compiled: &contract::CompiledCollection) -> Result<()> {
    let projected = CollectionLinks::for_plan(compiled.plan.declaration()).has_projected_order();
    with_partition(path, compiled, |epoch, shape, collection, mut head, run| {
        for first in (0..count).step_by(8) {
            let writes = (first..(first + 8).min(count))
                .map(|i| {
                    let mut fields = vec![
                        Value::Text(format!("r{i:08}")),
                        Value::Text(format!("note {i}")),
                    ];
                    if projected {
                        fields.push(Value::Number(i as f64 + 1.));
                    }
                    Write::Put(Row {
                        shape,
                        version: 1,
                        fields,
                    })
                })
                .collect();
            let edit = Edit {
                collection,
                op: OperationId {
                    epoch,
                    counter: (first / 8 + 1) as u64,
                },
                expected_head: head,
                writes,
            };
            let CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed {
                head: next,
                ..
            })) = run(CollectionOp::Edit(edit))
            else {
                return Err(format!("could not commit the fixture's row {first}").into());
            };
            head = next;
        }
        if projected && count > 0 {
            let window = read_window(run, 1)?;
            assert_eq!(
                window.rows.first().map(|row| &row.row.fields[1]),
                Some(&Value::Text(format!("note {}", count - 1))),
                "the fixture starts with the newest row"
            );
        }
        Ok(())
    })
}

pub fn read_rows(path: &Path) -> Result<OriginWindow> {
    read_partition(path, &notebook()?)
}

pub fn read_partition(
    path: &Path,
    compiled: &contract::CompiledCollection,
) -> Result<OriginWindow> {
    with_partition(path, compiled, |_, _, _, _, run| read_window(run, 256))
}

fn read_window(
    run: &mut dyn FnMut(CollectionOp) -> CollectionReply,
    limit: usize,
) -> Result<OriginWindow> {
    let CollectionReply::Read(Ok(window)) = run(CollectionOp::Read {
        from: Cut::Low,
        limit,
    }) else {
        return Err("could not read the stored fixture rows".into());
    };
    Ok(window)
}

fn notebook() -> Result<contract::CompiledCollection> {
    contract::compile_path_collection_mapped(&root().join("apps/notes/fixtures/local/app.contract"))
        .map_err(|error| error.to_string().into())
}

fn with_partition<T>(
    path: &Path,
    compiled: &contract::CompiledCollection,
    inspect: impl FnOnce(
        u64,
        u32,
        CollectionId,
        OriginHead,
        &mut dyn FnMut(CollectionOp) -> CollectionReply,
    ) -> Result<T>,
) -> Result<T> {
    let app_id = &compiled.plan.plan().app_id;
    let name = &compiled.plan.declaration().name;
    let schema = descriptor(&compiled.plan, app_id)?;
    let mut writer = Writer::launch(
        NativeDirectory::new(collection_partition(app_id, name), Default::default()),
        path,
        Partition {
            origin_links: if CollectionLinks::for_plan(compiled.plan.declaration())
                .has_projected_order()
            {
                ProjectedOrigin::LINKS
            } else {
                None
            },
            schema: &schema,
            app_id,
            name,
        },
    )
    .map_err(|error| error.to_string())?;
    let epoch = writer.epoch();
    let mut run = |op| {
        let work = Posted::Origin(CollectionWork { capability: (), op });
        if let Some(Answer::Origin { reply, .. }) = writer.post(work).expect("admit fixture work") {
            return reply;
        }
        loop {
            if let Step::Answered(Answer::Origin { reply, .. }) = writer.step() {
                return reply;
            }
        }
    };
    let CollectionReply::Opened(Ok(head)) = run(CollectionOp::Open {
        app_id: app_id.clone(),
        name: name.clone(),
    }) else {
        return Err("could not open the fixture collection".into());
    };
    let shape = shape_id(&compiled.plan)?;
    let collection = collection_id(app_id, name)
        .map_err(|error| format!("fixture collection identity: {error:?}"))?;
    let reading = inspect(epoch, shape, collection, head, &mut run);
    let closed = writer.close().map_err(|error| error.to_string());
    let reading = reading?;
    closed?;
    Ok(reading)
}
