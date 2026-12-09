// The styled Notebook pair's shared platform: the host measures every resolved run and
// paragraph, as a host whose text is the platform's does.

struct Styled;
impl StyledPlatform for Styled {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request.runs.first().map_or(17., |run| run.style.font_size);
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

fn open(envelope: &[u8], links: Links) -> Collecting {
    let platform = Box::new(Styled);
    let collection = include!("notebook_origin.expr");
    let engine = Collecting::from_styled_selected(
        envelope,
        7,
        platform,
        DEFAULT_VIEWPORT,
        links,
        collection,
        origin(),
    );
    drive(engine, envelope, collection)
}
