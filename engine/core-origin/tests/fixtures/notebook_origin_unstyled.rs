include!("notebook_host.rs");

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

fn run(collection: CollectionLinks) {
    let envelope = input(1);
    let engine = Collecting::new_selected(
        &envelope,
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        links().into(),
        collection,
        origin(),
    );
    drive(engine, &envelope, collection);
}
