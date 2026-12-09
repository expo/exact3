// What a session archive links of its engine beyond the drive, as the Apple session's exports
// reach it: completions and their work, cancellations, the URL and turns, a resize and a
// refusal. Run only when a second argument names a reply body, so the drive is unchanged.
#[inline(never)]
fn surface<E: Engine>(engine: &mut E) {
    let body = input(2);
    if body.is_empty() {
        return;
    }
    for work in engine.take_work() {
        let reply = Reply::Response {
            status: body.len() as u16,
            headers: Vec::new(),
            body: body.clone(),
        };
        println!("{:?}", engine.deliver(&work.capability, reply));
    }
    println!(
        "{:?} {} {}",
        engine.take_cancelled(),
        engine.url(),
        engine.turns(0).len()
    );
    let viewport = Viewport {
        width: body.len() as f32,
        ..DEFAULT_VIEWPORT
    };
    println!("{:?}", engine.resize(viewport));
    println!(
        "{:?}",
        engine.refuse(Acknowledgement::new(7, body.len() as u64, 0))
    );
}
