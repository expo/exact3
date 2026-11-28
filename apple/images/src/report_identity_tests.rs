// Across constructions that reuse a session number, UIKit sends only for views it still
// holds and cancels pending reports on dispose. See image_reports_stay_with_the_disposed_view.

use super::*;
use exact_engine_interim::{Linked, Links, WALK};

#[cfg(not(feature = "shown-archive"))]
type Source = captured::both::Source;
#[cfg(feature = "shown-archive")]
type Source = captured::shown::Source;

struct Host(*mut c_void);

unsafe extern "C" fn measure(_: *const u8, _: usize, size: f32, _: f32, out: *mut Metrics) {
    *out = Metrics::new(size, size, size);
}

impl Host {
    fn new(plan: &[u8], session: u64) -> Self {
        // The list rows install the typed entries; the links then return to the walked form.
        let mut registry = exact_apple_session::links::Registry::<Source>::core();
        registry.select_seek();
        registry.linked = Linked(Links::ALL, WALK);
        let host = Self(unsafe {
            exact_images_create_inputs(
                plan.as_ptr(),
                plan.len(),
                session,
                390.,
                844.,
                17.,
                Some(measure),
                registry.into_raw(),
            )
        });
        assert!(!host.0.is_null());
        unsafe {
            let revision = exact_images_take(host.0);
            assert!(!revision.is_null(), "expected the first image publication");
            let header = *revision::exact_revision_header(revision);
            assert_eq!(header.session, session);
            assert!(exact_images_acknowledge(
                host.0,
                &Acknowledgement::new(header.session, header.revision, header.generation),
            ));
            revision::exact_revision_release(revision);
        }
        host
    }

    fn session(&mut self) -> &mut ImageSession<Source> {
        unsafe { &mut *self.0.cast::<ImageSession<Source>>() }
    }

    fn shown(&mut self) -> (scene::NaturalImageSize, String, Target) {
        let session = self.session();
        let Ok(Answered::Node(Some(list))) = session.base.engine().unwrap().sync(Question::Find {
            test_id: "first".into(),
        }) else {
            panic!("missing list");
        };
        let shown = session.images.producer.snapshot();
        let image = shown
            .all_reading_order()
            .into_iter()
            .find(|&node| shown.row::<scene::ImageSource>(node).is_some())
            .expect("shown image");
        let (row, source) = shown.row::<scene::ImageSource>(image).unwrap();
        let size = scene::NaturalImageSize {
            session: shown.header.session,
            revision: shown.header.revision,
            node: image,
            generation: shown.item(image).unwrap().node.generation,
            width: 16.,
            height: 48.,
            source_offset: 0,
            source_count: source.len() as u32,
        };
        assert_ne!(row.kind, 0, "the fixture must display its system symbol");
        let list = Target::new(
            shown.header.revision,
            list,
            shown.item(list).unwrap().node.generation,
        );
        (size, source.clone(), list)
    }

    fn size(&self, size: scene::NaturalImageSize, source: &str) -> bool {
        unsafe { exact_images_sizes(self.0, &size, 1, source.as_ptr(), source.len()) }
    }

    fn scroll(&self, session: u64, list: Target) -> bool {
        unsafe { scroll(self.0, session, &list, 10_000.) }
    }

    fn state(&mut self, image: u32) -> (Option<(f32, f32)>, Vec<String>, u64) {
        let engine = self.session().base.engine().unwrap();
        let dimensions = engine
            .engine
            .image_read(|kernel, _, _| {
                kernel
                    .arena()
                    .intrinsic(kernel.node(image).unwrap().key.index)
            })
            .unwrap();
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
            test_id: "edges".into(),
        }) else {
            panic!("missing edge counter");
        };
        let Ok(Answered::Texts(texts)) = engine.sync(Question::Text { node }) else {
            panic!("missing edge counter text");
        };
        (dimensions, texts, engine.engine.next_turn_index())
    }

    fn has_publication(&self) -> bool {
        unsafe {
            let revision = exact_images_take(self.0);
            if revision.is_null() {
                return false;
            }
            revision::exact_revision_release(revision);
            true
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        unsafe { exact_images_free(self.0) }
    }
}

#[test]
fn replacement_refuses_image_reports_from_a_different_session_number() {
    let plan = contract::compile(include_str!("../tests/scroll/app.contract"))
        .unwrap()
        .encode();
    let mut first = Host::new(&plan, 28);
    let (size, source, list) = first.shown();
    drop(first);
    let mut replacement = Host::new(&plan, 29);
    let (current, current_source, current_list) = replacement.shown();
    assert_ne!(size.session, current.session);
    assert_eq!(size.revision, current.revision);
    assert_eq!(size.node, current.node);
    assert_eq!(size.generation, current.generation);
    assert_eq!(source, current_source);
    assert_eq!(list, current_list);
    let before = replacement.state(size.node);
    assert_eq!(before.0, None);
    assert_eq!(before.1, ["First: 0 Second: 0"]);
    assert!(!replacement.has_publication());

    let accepted = replacement.size(size, &source);
    assert_eq!(replacement.state(size.node), before, "foreign size batch");
    assert!(
        !replacement.has_publication(),
        "foreign size batch published"
    );
    assert!(!accepted, "foreign size batch was accepted");
    assert!(replacement
        .session()
        .base
        .image_error()
        .starts_with("image size WrongSession;"));

    let accepted = replacement.scroll(size.session, list);
    assert_eq!(replacement.state(size.node), before, "foreign scroll");
    assert!(!replacement.has_publication(), "foreign scroll published");
    assert!(!accepted, "foreign scroll was accepted");
    assert_eq!(
        replacement.session().base.image_error(),
        "invalid image scroll; report a finite offset from the current session"
    );

    assert!(replacement.size(current, &source));
    assert!(replacement.scroll(current.session, list));
    let (dimensions, edges, turns) = replacement.state(size.node);
    assert_eq!(dimensions, Some((16., 48.)));
    assert_eq!(edges, ["First: 1 Second: 0"]);
    assert!(turns > before.2);
    assert!(replacement.has_publication());
}
