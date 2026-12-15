//! The real `apps/notes` and `apps/shop` plans driven through the Android session, read back
//! from the delta wire the view applies (LLP 1207 D5, Q2).
//!
//! Shop's image nodes are admitted only in the image selection the device build links, so
//! its tests run under `--cfg exact_canvas_images`; the plain selection checks that it is
//! refused by name.

#[path = "apps/capability_door.rs"]
mod capability_door;
mod wire;

use exact_android::{FixedMeasure, PendingHttp, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use wire::{Applied, Mirror, DISABLED, PRESSABLE};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The app's compiled plan, compiled once per test binary.
fn plan(app: &str) -> Result<Vec<u8>, String> {
    type Plans = Mutex<HashMap<String, Result<Vec<u8>, String>>>;
    static PLANS: OnceLock<Plans> = OnceLock::new();
    let mut plans = PLANS.get_or_init(Plans::default).lock().unwrap();
    let compiled = plans.entry(app.into()).or_insert_with(|| {
        let path = repo().join("apps").join(app).join("app.contract");
        contract::compile_path(&path)
            .map(|p| p.encode())
            .map_err(|e| format!("{e:?}"))
    });
    compiled.clone()
}

fn data(app: &str, file: &str) -> Vec<u8> {
    std::fs::read(repo().join("apps").join(app).join("data").join(file)).unwrap()
}

/// A session and the node table its deltas built, as the Android view holds them.
struct Phone {
    session: Session,
    mirror: Mirror,
    app: &'static str,
}

impl Phone {
    fn boot(app: &'static str) -> Result<Self, String> {
        let viewport = Viewport {
            width: 393.0,
            height: 851.0,
            font: 16.0,
        };
        let plan = plan(app)?;
        let session = Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure)?;
        let mut phone = Self {
            session,
            mirror: Mirror::default(),
            app,
        };
        let first = phone.pump();
        assert!(
            first.first().is_some_and(|a| a.whole),
            "boot publishes a whole scene"
        );
        Ok(phone)
    }

    /// Apply every pending delta to the mirror.
    fn pump(&mut self) -> Vec<Applied> {
        let mut out = Vec::new();
        while let Some(bytes) = self.session.take_and_acknowledge_delta() {
            let bytes = bytes.to_vec();
            out.push(self.mirror.apply(&bytes));
        }
        assert_eq!(self.session.last_error(), "", "session error");
        out
    }

    fn requests(&mut self) -> Vec<PendingHttp> {
        self.session.take_http_requests()
    }

    fn reply(&mut self, req: &PendingHttp, file: &str) -> Vec<Applied> {
        let body = data(self.app, file);
        let json = vec![("content-type".into(), "application/json".into())];
        assert!(self.session.complete_http(req.id, 200, json, body, 1));
        self.pump()
    }

    fn node(&self, test_id: &str) -> Option<u32> {
        self.mirror.by_test_id(test_id)
    }

    fn texts(&self, test_id: &str) -> Vec<String> {
        self.node(test_id)
            .map(|id| self.mirror.texts_under(id))
            .unwrap_or_default()
    }

    /// Press a node by id the way the view does: at the revision and generation it holds.
    fn press_node(&mut self, id: u32) -> bool {
        let generation = self.mirror.nodes[&id].generation;
        self.session.press(self.mirror.revision, id, generation, 1)
    }

    fn press(&mut self, test_id: &str) -> Result<Vec<Applied>, String> {
        let id = self
            .node(test_id)
            .ok_or_else(|| format!("no reachable node {test_id}"))?;
        if !self.press_node(id) {
            return Err(format!("press {test_id} refused"));
        }
        Ok(self.pump())
    }

    /// The pressable owning a test id: the node itself or its nearest pressable ancestor.
    fn pressable(&self, test_id: &str) -> Option<u32> {
        let mut at = self.mirror.any_by_test_id(test_id).into_iter().next()?;
        loop {
            let node = self.mirror.nodes.get(&at)?;
            if node.flags & PRESSABLE != 0 {
                return Some(at);
            }
            at = node.parent;
        }
    }
}

/// Every node carrying one of `test_ids` is in the table but behind an inert node, so the
/// view neither paints, hit-tests nor exposes it to accessibility.
fn occluded(m: &Mirror, test_ids: &[&str]) -> Result<(), String> {
    for t in test_ids {
        let ids = m.any_by_test_id(t);
        if ids.is_empty() {
            return Err(format!(
                "{t} is not in the table: occlusion is not what hid it"
            ));
        }
        if let Some(id) = ids.into_iter().find(|&id| !m.occluded(id)) {
            return Err(format!(
                "{t} (node {id}) stays reachable behind the covering route"
            ));
        }
    }
    Ok(())
}

fn shows(phone: &Phone, test_id: &str, texts: &[&str]) -> Result<(), String> {
    let got = phone.texts(test_id);
    if got != texts {
        return Err(format!("{test_id} shows {got:?}, expected {texts:?}"));
    }
    Ok(())
}

fn refused_without_effect(phone: &mut Phone, node: u32) -> Result<(), String> {
    check_refusal(phone, |p| p.press_node(node))
        .map_err(|error| format!("press on node {node}: {error}"))
}

fn check_refusal(phone: &mut Phone, turn: impl FnOnce(&mut Phone) -> bool) -> Result<(), String> {
    let before = phone.mirror.revision;
    let accepted = turn(phone);
    let deltas = phone.pump().len();
    let requests = phone.requests().len();
    let aborted = phone.session.take_aborted_http();
    let after = phone.mirror.revision;
    if accepted || deltas != 0 || requests != 0 || !aborted.is_empty() || after != before {
        return Err(format!(
            "refused turn left changed state or effects (accepted={accepted}, deltas={deltas}, requests={requests}, aborted={aborted:?}, revision={before}->{after})"
        ));
    }
    Ok(())
}

fn body_json(req: &PendingHttp) -> Result<serde_json::Value, String> {
    serde_json::from_slice(&req.body).map_err(|e| format!("{} {}: body {e}", req.method, req.url))
}

fn one(requests: Vec<PendingHttp>) -> PendingHttp {
    assert_eq!(requests.len(), 1, "one request: {requests:?}");
    requests.into_iter().next().unwrap()
}

/// Each delta is a change, not the scene again: never whole, and it encodes fewer than
/// `nodes / share` nodes of the table it changed.
fn incremental(deltas: &[Applied], nodes: usize, share: usize) -> Result<(), String> {
    if deltas.is_empty() {
        return Err("no delta published".into());
    }
    match deltas
        .iter()
        .find(|a| a.whole || a.encoded * share >= nodes)
    {
        Some(a) => Err(format!("{a:?} re-sends 1/{share} or more of {nodes} nodes")),
        None => Ok(()),
    }
}

#[test]
fn notes_list_detail_save_and_back_through_the_wire() {
    let mut p = Phone::boot("notes").unwrap();
    let list = one(p.requests());
    assert_eq!(
        (list.method.as_str(), list.url.as_str()),
        ("GET", "https://notes.example/notes")
    );
    assert!(list.body.is_empty());
    p.reply(&list, "notes.json");
    shows(&p, "list", &["Groceries", "Ideas"]).unwrap();
    let row1 = p.pressable("row-1").unwrap();

    // A pushed detail covers the list: its rows stay in the table, inert, and refuse presses.
    let pushed = p.press("row-2").unwrap();
    incremental(&pushed, p.mirror.nodes.len(), 1).unwrap();
    let detail = one(p.requests());
    assert_eq!(detail.url, "https://notes.example/notes/2");
    occluded(&p.mirror, &["row-1", "row-2", "list"]).unwrap();
    refused_without_effect(&mut p, row1).unwrap();
    p.reply(&detail, "note-2.json");
    assert!(p.node("title").is_some() && p.node("save").is_some());

    // The field's edit and the save carry the body the server reads.
    let title = p.node("title").unwrap();
    let generation = p.mirror.nodes[&title].generation;
    assert!(p.session.text(
        p.mirror.revision,
        title,
        generation,
        "Ideas, sorted".into(),
        2
    ));
    p.pump();
    p.press("save").unwrap();
    let save = one(p.requests());
    assert_eq!(
        (save.method.as_str(), save.url.as_str()),
        ("PATCH", "https://notes.example/notes/2")
    );
    assert_eq!(
        body_json(&save).unwrap(),
        serde_json::json!({"id": "2", "title": "Ideas, sorted"})
    );
    let content_type = save
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    assert!(
        content_type.is_some_and(|(_, v)| v.contains("json")),
        "{:?}",
        save.headers
    );
    p.reply(&save, "note-2-saved.json");
    let refresh = one(p.requests());
    assert_eq!(refresh.url, "https://notes.example/notes");

    assert!(p.session.set_dark(true));
    assert!(p.pump()[0].whole);
    occluded(&p.mirror, &["row-1", "list"]).unwrap();
    // Back uncovers the list even after a theme change republished the hidden rows.
    assert!(p.session.back(3));
    p.pump();
    assert!(p.mirror.painted().contains(&row1));
    p.reply(&refresh, "notes-saved.json");
    shows(&p, "list", &["Groceries", "Ideas, sorted"]).unwrap();
    assert!(
        p.node("title").is_none(),
        "the detail left the table or is covered"
    );
    p.press("row-1").unwrap();
    assert_eq!(one(p.requests()).url, "https://notes.example/notes/1");
}

/// W1: each check above refuses its seeded failure.
#[test]
fn notes_checks_refuse_their_seeds() {
    let mut p = Phone::boot("notes").unwrap();
    let list = one(p.requests());
    p.reply(&list, "notes.json");
    let row1 = p.pressable("row-1").unwrap();
    p.press("row-2").unwrap();
    let detail = one(p.requests());

    // (a) A covered route whose inert flag never reached the view stays reachable.
    let mut seeded = p.mirror.clone();
    for n in seeded.nodes.values_mut() {
        n.inert = false;
    }
    let err = occluded(&seeded, &["row-1"]).unwrap_err();
    assert!(err.contains("stays reachable"), "{err}");

    // (b) The refusal check fails on a press the session accepts (a live control).
    p.reply(&detail, "note-2.json");
    let save = p.pressable("save").unwrap();
    let err = refused_without_effect(&mut p, save).unwrap_err();
    assert!(err.contains("accepted=true"), "{err}");
    let _ = p.requests();
    refused_without_effect(&mut p, row1).unwrap();

    // (c) A wrong reply does not show the note; a missing action does not navigate.
    let mut wrong = Phone::boot("notes").unwrap();
    let list = one(wrong.requests());
    wrong.reply(&list, "notes-saved.json");
    let err = shows(&wrong, "list", &["Groceries", "Ideas"]).unwrap_err();
    assert!(err.contains("Ideas, sorted"), "{err}");
    let err = wrong.press("row-9").unwrap_err();
    assert!(err.contains("no reachable node row-9"), "{err}");
    assert!(wrong.requests().is_empty());
}

#[cfg(not(exact_canvas_images))]
#[test]
fn shop_is_refused_by_name_without_the_image_selection() {
    let err = Phone::boot("shop").err().expect("shop needs image nodes");
    assert!(err.contains("node.Image"), "{err}");
    let app = exact_android::window::AndroidApp::from_bytes(&plan("shop").unwrap()).unwrap();
    let err = Session::new_in_app(
        &app,
        2,
        true,
        false,
        "/",
        None,
        Viewport {
            width: 393.0,
            height: 851.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        FixedMeasure,
        || {},
    )
    .err()
    .expect("multi-window shop needs image nodes");
    assert!(err.contains("node.Image"), "{err}");
}

#[test]
fn a_disabled_control_is_published_disabled_and_refused() {
    let src = r##"
component App
  state taps = 0
  action bump
    taps = taps + 1
  view
    column width="100%" height="100%"
      button press=bump disabled=(taps > 0) testId="once"
        text `Taps: ${taps}` testId="count"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    };
    let session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let mut p = Phone {
        session,
        mirror: Mirror::default(),
        app: "none",
    };
    p.pump();
    let once = p.pressable("once").unwrap();
    assert_eq!(p.mirror.nodes[&once].flags & DISABLED, 0);
    let pressed = p.press("once").unwrap();
    incremental(&pressed, p.mirror.nodes.len(), 1).unwrap();
    shows(&p, "count", &["Taps: 1"]).unwrap();
    assert_ne!(
        p.mirror.nodes[&once].flags & DISABLED,
        0,
        "the view reads it disabled"
    );
    refused_without_effect(&mut p, once).unwrap();
    shows(&p, "count", &["Taps: 1"]).unwrap();
}

#[cfg(all(exact_canvas_images, exact_dynamic_colours))]
mod shop {
    use super::*;
    use wire::SCROLLS;

    fn op(req: &PendingHttp) -> Result<(String, serde_json::Value), String> {
        if req.method != "POST" || req.url != "https://shop.example/api" {
            return Err(format!("{} {}", req.method, req.url));
        }
        let json = req
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.contains("json"));
        if !json {
            return Err(format!("no JSON content type: {:?}", req.headers));
        }
        let body = body_json(req)?;
        let name = body["operationName"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        Ok((name, body["variables"].clone()))
    }

    fn home(p: &mut Phone) {
        let req = one(p.requests());
        assert_eq!(op(&req).unwrap().0, "Home");
        p.reply(&req, "home.json");
        shows(p, "best-seller-0", &["Breakwater Jacket", "$142.37"]).unwrap();
    }

    #[cfg(all(
        exact_native,
        exact_native_views,
        exact_local_calls,
        feature = "app-modules",
        any(not(exact_core_product), exact_clock)
    ))]
    #[test]
    fn shop_item_code_opens_the_product_returned_by_search() {
        use exact_plan::Value;

        let mut p = Phone::boot("shop").unwrap();
        p.session.set_test_clock_ms(0.0);
        home(&mut p);
        p.press("tab-search").unwrap();
        let entry = &p.mirror.native_views.as_ref().unwrap().upserts[0];
        assert_eq!(entry.tag, "local-s10-item-entry-item-entry");
        assert!(p.session.native_event(
            p.mirror.revision,
            entry.node,
            p.mirror.nodes[&entry.node].generation,
            exact_scene::NativeEvent::Message as u32,
            r#"{"exact:event":"entered","args":["abc42"]}"#.into(),
            1,
        ));
        let (ticket, _) = wire::local_call(
            &p.session.take_local_calls(),
            "local/item-code",
            "normalize",
            Value::list(vec![Value::record(vec![Value::from("abc42")])]),
        );
        assert!(p.requests().is_empty());
        assert!(p
            .session
            .complete_local_call(ticket, Some(Value::from("ABC42").to_bytes()), 1));
        p.pump();
        let debounce = p.session.next_deadline().expect("search debounce");
        p.session.set_test_clock_ms(debounce.at_ms);
        assert_eq!(
            p.session
                .wake_deadline(debounce.token, debounce.at_ms as u64),
            exact_android::WakeOutcome::Ran
        );
        p.pump();
        let search = one(p.requests());
        let (name, vars) = op(&search).unwrap();
        assert_eq!(
            (name.as_str(), vars["query"].as_str()),
            ("Search", Some("ABC42"))
        );
        p.reply(&search, "search-1.json");
        p.press("search-result-0").unwrap();
        let product = one(p.requests());
        let (name, vars) = op(&product).unwrap();
        assert_eq!(
            (name.as_str(), vars["handle"].as_str()),
            ("Product", Some("hearthline-jacket"))
        );
        p.reply(&product, "product-hearthline.json");
        shows(&p, "product-title", &["Hearthline Jacket"]).unwrap();
    }

    #[test]
    fn shop_home_product_collection_scroll_and_cart_through_the_wire() {
        let mut p = Phone::boot("shop").unwrap();
        home(&mut p);
        let best = p.pressable("best-seller-0").unwrap();
        let area = |m: &Mirror, id: u32| m.nodes[&id].frame[2] * m.nodes[&id].frame[3];
        let tabs = p.node("tabs").unwrap();
        assert!(area(&p.mirror, tabs) > 0.0, "Home shows the tab bar");

        // A pushed product covers Home, and the tab bar collapses beneath it: neither is
        // drawn, hit or exposed.
        p.press("best-seller-0").unwrap();
        let req = one(p.requests());
        let (name, vars) = op(&req).unwrap();
        assert_eq!(
            (name.as_str(), vars["handle"].as_str()),
            ("Product", Some("breakwater-jacket"))
        );
        occluded(&p.mirror, &["best-seller-0", "home-scroll"]).unwrap();
        assert_eq!(
            area(&p.mirror, tabs),
            0.0,
            "the tab bar collapses under the product"
        );
        refused_without_effect(&mut p, best).unwrap();
        p.reply(&req, "product-breakwater.json");
        shows(&p, "product-title", &["Breakwater Jacket"]).unwrap();

        assert!(p.session.set_dark(true));
        assert!(p.pump()[0].whole);
        occluded(&p.mirror, &["best-seller-0", "home-scroll"]).unwrap();
        // Back uncovers Home with its rows live again.
        assert!(p.session.back(2));
        p.pump();
        shows(&p, "best-seller-0", &["Breakwater Jacket", "$142.37"]).unwrap();
        assert!(p.mirror.painted().contains(&best));
        assert!(!p.mirror.occluded(best));
        assert!(area(&p.mirror, tabs) > 0.0, "the tab bar returns with Home");

        // A collection's virtualized grid scrolls and publishes later rows incrementally.
        p.press("collection-chip-0").unwrap();
        let req = one(p.requests());
        assert_eq!(op(&req).unwrap().0, "CollectionProducts");
        p.reply(&req, "collection-1.json");
        shows(&p, "product-card-0", &["Hearthline Jacket", "$123.58"]).unwrap();
        let grid = p.node("product-grid").unwrap();
        assert_ne!(p.mirror.nodes[&grid].flags & SCROLLS, 0);
        assert!(
            p.node("product-card-20").is_none(),
            "row 10 is not mounted yet"
        );
        assert!(p.session.scroll(grid, 3000.0, 3));
        let scrolled = p.pump();
        incremental(&scrolled, p.mirror.nodes.len(), 2).unwrap();
        let later: Vec<String> = (8..24)
            .map(|i| format!("product-card-{i}"))
            .filter(|t| p.node(t).is_some())
            .collect();
        assert!(!later.is_empty(), "scrolling mounts later rows");
        for r in p.requests() {
            assert_eq!(
                op(&r).unwrap().0,
                "CollectionProducts",
                "only the next page is asked"
            );
        }
        assert!(p.session.scroll(grid, 0.0, 4));
        p.pump();

        // A product from the grid; add-to-cart is disabled while its request is in flight.
        p.press("product-card-0").unwrap();
        let req = one(p.requests());
        assert_eq!(op(&req).unwrap().1["handle"], "hearthline-jacket");
        p.reply(&req, "product-hearthline.json");
        let add = p.pressable("add-to-cart").unwrap();
        assert_eq!(p.mirror.nodes[&add].flags & DISABLED, 0);
        p.press("add-to-cart").unwrap();
        let create = one(p.requests());
        let (name, vars) = op(&create).unwrap();
        assert_eq!(name, "CartCreate");
        assert_eq!(
            vars["lines"][0]["merchandiseId"],
            "variant-hearthline-jacket-fern"
        );
        assert_ne!(
            p.mirror.nodes[&add].flags & DISABLED,
            0,
            "busy disables add-to-cart"
        );
        refused_without_effect(&mut p, add).unwrap();

        // The cart's reply navigates; its quantity control changes one row.
        p.reply(&create, "cart-create.json");
        shows(&p, "qty-0", &["1"]).unwrap();
        shows(&p, "cart-subtotal", &["$123.58"]).unwrap();
        let inc = p.press("qty-inc-0").unwrap();
        let update = one(p.requests());
        assert_eq!(op(&update).unwrap().1["lines"][0]["quantity"], 2);
        incremental(&inc, p.mirror.nodes.len(), 8).unwrap();
        let replied = p.reply(&update, "cart-update-2.json");
        incremental(&replied, p.mirror.nodes.len(), 8).unwrap();
        shows(&p, "qty-0", &["2"]).unwrap();
        shows(&p, "cart-subtotal", &["$247.16"]).unwrap();
    }

    /// W1: the Shop checks refuse a wrong reply, a missing action and a dropped body.
    #[test]
    fn shop_checks_refuse_their_seeds() {
        let mut p = Phone::boot("shop").unwrap();
        let req = one(p.requests());

        // (c) A request whose body was dropped on the way names no operation.
        let mut stripped = req.clone();
        stripped.body.clear();
        assert!(op(&stripped).unwrap_err().contains("body"));
        let mut untyped = req.clone();
        untyped.headers.clear();
        assert!(op(&untyped).unwrap_err().contains("content type"));

        // (c) The wrong reply leaves Home without its best seller.
        p.reply(&req, "collection-1.json");
        assert!(shows(&p, "best-seller-0", &["Breakwater Jacket", "$142.37"]).is_err());

        let mut p = Phone::boot("shop").unwrap();
        home(&mut p);
        // (c) A missing action leaves Home uncovered.
        assert!(p.press("best-seller-99").is_err());
        assert!(occluded(&p.mirror, &["best-seller-0"]).is_err());
        // (a) The covered Home with its inert flags dropped is caught.
        p.press("best-seller-0").unwrap();
        let mut seeded = p.mirror.clone();
        for n in seeded.nodes.values_mut() {
            n.inert = false;
        }
        assert!(occluded(&seeded, &["best-seller-0"])
            .unwrap_err()
            .contains("reachable"));
    }

    #[cfg(all(feature = "tier2-text", exact_tier2_text))]
    #[test]
    fn shop_boots_on_tier2_emitting_glyph_lines_on_balanced_headings_and_product_cards() {
        use exact_text_android::{AndroidShaperBridge, HostGlyph, HostShapeRequest, HostShapedRun};

        struct MockAndroidBridge;
        impl AndroidShaperBridge for MockAndroidBridge {
            fn shape_run(&mut self, req: &HostShapeRequest<'_>) -> HostShapedRun {
                let utf16: Vec<u16> = req.context.encode_utf16().collect();
                let end = (req.target_utf16_start + req.target_utf16_len).min(utf16.len());
                let mut glyphs = Vec::with_capacity(end.saturating_sub(req.target_utf16_start));
                let mut total = 0.0f32;
                let scale = if req.weight >= 600 { 0.62 } else { 0.55 };
                for (i, &u) in utf16[req.target_utf16_start..end].iter().enumerate() {
                    let adv = if u == b' ' as u16 {
                        req.size * 0.3
                    } else {
                        req.size * scale
                    };
                    glyphs.push(HostGlyph {
                        id: u32::from(u),
                        face_key: req.face_key.to_owned(),
                        advance: adv,
                        x_offset: 0.0,
                        y_offset: 0.0,
                        utf16_index: (req.target_utf16_start + i) as u32,
                    });
                    total += adv;
                }
                HostShapedRun {
                    total_advance: total,
                    glyphs,
                }
            }

            fn font_metrics(
                &mut self,
                _face_key: &str,
                size: f32,
                _weight: u16,
            ) -> exact_layout::FontMetrics {
                exact_layout::FontMetrics {
                    ascent: size * 0.82,
                    descent: size * 0.22,
                    line_gap: 0.0,
                    x_height: size * 0.5,
                    alphabetic_baseline: 0.0,
                    ideographic_baseline: -(size * 0.22),
                    hanging_baseline: size * 0.82,
                }
            }

            fn word_boundaries(&mut self, _text: &str, _lang_tag: &str) -> Option<Vec<usize>> {
                None
            }

            fn provider_version(&self) -> String {
                "mock-android-tier2-shop".to_owned()
            }
        }

        let viewport = Viewport {
            width: 393.0,
            height: 851.0,
            font: 16.0,
        };
        let plan_bytes = plan("shop").unwrap();
        let session = Session::boot_tier2_with_bridge(
            &plan_bytes,
            1,
            viewport,
            SafeAreaInsets::default(),
            FixedMeasure,
            MockAndroidBridge,
        )
        .expect("boot apps/shop on Tier-2");
        let mut p = Phone {
            session,
            mirror: Mirror::default(),
            app: "shop",
        };
        p.pump();
        home(&mut p);

        // Home featured collection hero title and best-seller ProductCard titles must carry
        // decoded EXGL v3 GlyphLines in both the session snapshot and the Android delta wire.
        let glyph_nodes_under = |phone: &Phone, test_id: &str| -> Vec<(u32, String)> {
            let root = phone.node(test_id).expect(test_id);
            let mut out = Vec::new();
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                if let Some(wire) = phone.mirror.glyph_lines.get(&id) {
                    let doc = exact_scene::exgl::decode_base64(wire)
                        .expect("valid EXGL v3 payload on apps/shop");
                    assert!(!doc.lines.is_empty(), "node {id} under {test_id} has lines");
                    out.push((id, doc.source_text));
                }
                if let Some(node) = phone.mirror.nodes.get(&id) {
                    stack.extend(node.children.iter().rev().copied());
                }
            }
            out
        };

        let featured_glyphs = glyph_nodes_under(&p, "featured-collection");
        assert!(
            featured_glyphs
                .iter()
                .any(|(_, text)| !text.is_empty() && text != "Shop now" && text != "FEATURED COLLECTION"),
            "featured-collection balanced hero title must emit EXGL GlyphLines: {featured_glyphs:?}"
        );
        let card_glyphs = glyph_nodes_under(&p, "best-seller-0");
        assert!(
            card_glyphs
                .iter()
                .any(|(_, text)| text == "Breakwater Jacket"),
            "ProductCard balanced title must emit EXGL GlyphLines: {card_glyphs:?}"
        );

        // Navigate into ProductScreen and verify the balanced h1 (`product-title`) emits GlyphLines.
        p.press("best-seller-0").unwrap();
        let req = one(p.requests());
        p.reply(&req, "product-breakwater.json");
        let title_id = p.node("product-title").expect("product-title");
        let title_wire = p
            .mirror
            .glyph_lines
            .get(&title_id)
            .expect("product-title must emit EXGL GlyphLines");
        let title_doc = exact_scene::exgl::decode_base64(title_wire).expect("valid EXGL v3");
        assert_eq!(title_doc.source_text, "Breakwater Jacket");
        assert!(!title_doc.lines.is_empty());

        // Go back to Home, open CollectionRoute (exercises single-line nowrap+hidden+ellipsis
        // navbar title + virtualized list ProductCard with line-clamp=2 + text-wrap=balance!).
        assert!(p.session.back(2));
        p.pump();
        p.press("collection-chip-0").unwrap();
        let coll_req = one(p.requests());
        p.reply(&coll_req, "collection-1.json");
        let coll_card_glyphs = glyph_nodes_under(&p, "product-card-0");
        assert!(
            coll_card_glyphs
                .iter()
                .any(|(_, text)| text == "Hearthline Jacket"),
            "CollectionRoute virtualized ProductCard title must emit EXGL GlyphLines: {coll_card_glyphs:?}"
        );

        // Also exercise kept-answers Tier-2 boot path (`boot_tier2_with_bridge_and_kept`).
        let mut kept_session = Session::boot_tier2_with_bridge_and_kept(
            &plan_bytes,
            2,
            viewport,
            SafeAreaInsets::default(),
            FixedMeasure,
            MockAndroidBridge,
            None,
        )
        .expect("boot_tier2_with_bridge_and_kept");
        let kept_delta = kept_session
            .take_and_acknowledge_delta()
            .expect("kept initial delta")
            .to_vec();
        let mut kept_mirror = Mirror::default();
        kept_mirror.apply(&kept_delta);
        assert!(
            !kept_mirror.glyph_lines.is_empty(),
            "kept Tier-2 boot must emit EXGL GlyphLines"
        );
    }
}

/// A plan without `viewport-fit="cover"` is laid out in the safe area, as `ExactActivity` sizes
/// it before the first revision is taken; one that declares it keeps the window and its insets.
#[cfg(exact_native)]
#[test]
fn notes_takes_the_safe_area_and_a_cover_plan_the_window() {
    let window = Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    };
    let bars = SafeAreaInsets {
        top: 49.5,
        right: 0.0,
        bottom: 16.0,
        left: 0.0,
    };
    let safe = Viewport {
        height: window.height - bars.top - bars.bottom,
        ..window
    };
    let mut notes = Session::boot(&plan("notes").unwrap(), 1, window, bars, FixedMeasure).unwrap();
    assert!(!notes.viewport_cover());
    assert!(notes.resize(safe, SafeAreaInsets::default(), 0));
    let mut m = Mirror::default();
    let mut first = None;
    while let Some(bytes) = notes.take_and_acknowledge_delta() {
        let bytes = bytes.to_vec();
        first.get_or_insert(m.apply(&bytes));
    }
    assert!(first.is_some_and(|a| a.whole));
    let root = m.nodes[&m.roots[0]].frame;
    assert_eq!(
        (root[2], root[3]),
        (safe.width, safe.height),
        "the root fills the safe area"
    );

    let cover = r##"
component App
  view
    column viewport-fit="cover" width="100%" height="100%"
      text "Edge to edge"
"##;
    let plan = contract::compile(cover).unwrap().encode();
    let edge = Session::boot(&plan, 2, window, bars, FixedMeasure).unwrap();
    assert!(edge.viewport_cover(), "a cover plan keeps the whole window");
}

/// The links `build.sh` emits for a product are made in the device's selection: Shop's native
/// properties (`viewport-fit`, `navigationBack`) need the native tables, which an emitter built
/// without `exact_native` leaves out, and the product then refuses Shop at boot.
#[test]
fn shop_product_links_carry_the_native_tables_only_in_the_device_selection() {
    let plan = exact_plan::Plan::decode(&plan("shop").unwrap()).unwrap();
    let links = exact_core_link::emit_images(&plan).unwrap();
    let native = links.contains("native_tables::NativeTables::select::<");
    assert_eq!(native, cfg!(exact_native), "native tables linked: {native}");
    if !cfg!(exact_native) {
        assert!(
            links.contains("native: None"),
            "the host-built emitter is the seed"
        );
    }
}

/// A launch GET that declares a header of its own is sent by the session with it, so it is
/// not preloaded; a GET with only the `Accept` every request sends is. W1: a predicate that
/// ignores headers (the preload the Activity used to reuse for any GET) admits the keyed one.
#[test]
fn a_launch_get_with_its_own_headers_is_not_preloaded() {
    let src = r##"
type Row = {
  id: string,
}

source keyed() -> Row[4]:
  url "https://api.example/keyed"
  header "X-Api-Key" "k1"

source bare() -> Row[4]:
  url "https://api.example/bare"

component App:
  resource keyedRows = keyed() as shape Row[4] else empty()
  resource bareRows = bare() as shape Row[4] else empty()
  view:
    column width="100%" height="100%":
      text "rows"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let urls = exact_android::launch_urls(&plan, "/");
    assert_eq!(urls, ["https://api.example/bare"]);

    // The session sends both, each with its declared headers.
    let viewport = Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    };
    let mut s = Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let sent = s.take_http_requests();
    let keyed = sent.iter().find(|r| r.url.ends_with("/keyed")).unwrap();
    let bare = sent.iter().find(|r| r.url.ends_with("/bare")).unwrap();
    assert!(keyed
        .headers
        .iter()
        .any(|(k, v)| k == "X-Api-Key" && v == "k1"));
    assert!(!exact_android::preload_stands_in(
        &keyed.method,
        &keyed.headers
    ));
    assert!(exact_android::preload_stands_in(
        &bare.method,
        &bare.headers
    ));
    let notes = exact_android::launch_urls(&crate::plan("notes").unwrap(), "/");
    assert_eq!(notes, ["https://notes.example/notes"]);

    // Seed: the old rule, any GET, preloads the keyed request without its key.
    let any_get = |m: &str, _: &[(String, String)]| m.eq_ignore_ascii_case("GET");
    assert!(any_get(&keyed.method, &keyed.headers));
    assert!(!exact_android::preload_stands_in("POST", &bare.headers));
}

/// `ExactActivity.drainHttpRequests` reads the frame whole before it sends anything: the
/// decoder below is its rule, and a frame it does not read to its exact end is refused.
fn decode_requests(frame: &[u8]) -> Result<Vec<PendingHttp>, String> {
    struct Frame<'a>(&'a [u8], usize);
    impl Frame<'_> {
        fn take(&mut self, n: usize) -> Result<&[u8], String> {
            let at = self.1;
            let end = at.checked_add(n).filter(|&e| e <= self.0.len());
            let end = end.ok_or_else(|| format!("truncated at {at} wanting {n}"))?;
            self.1 = end;
            Ok(&self.0[at..end])
        }
        fn len(&mut self) -> Result<usize, String> {
            Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize)
        }
        fn text(&mut self) -> Result<String, String> {
            let n = self.len()?;
            String::from_utf8(self.take(n)?.to_vec()).map_err(|e| format!("not UTF-8: {e}"))
        }
    }
    let mut f = Frame(frame, 0);
    let mut out = Vec::new();
    for _ in 0..f.len()? {
        let id = u64::from_le_bytes(f.take(8)?.try_into().unwrap());
        let (method, url) = (f.text()?, f.text()?);
        let mut headers = Vec::new();
        for _ in 0..f.len()? {
            headers.push((f.text()?, f.text()?));
        }
        let n = f.len()?;
        let body = f.take(n)?.to_vec();
        out.push(PendingHttp {
            id,
            method,
            url,
            headers,
            body,
        });
    }
    if f.1 != frame.len() {
        return Err(format!("{} bytes past the last request", frame.len() - f.1));
    }
    Ok(out)
}

#[test]
fn http_requests_round_trip_through_their_frame_and_a_damaged_frame_is_refused() {
    let requests = vec![
        PendingHttp {
            id: 7,
            method: "POST".into(),
            url: "https://shop.example/api?q=é".into(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Note".into(), "naïve ✓".into()),
            ],
            body: r#"{"title":"Idées, triées"}"#.as_bytes().to_vec(),
        },
        PendingHttp {
            id: u64::MAX,
            method: "GET".into(),
            url: "https://notes.example/notes".into(),
            headers: Vec::new(),
            body: Vec::new(),
        },
    ];
    let frame = exact_android::encode_http_requests(&requests).unwrap();
    assert_eq!(decode_requests(&frame).unwrap(), requests);
    let empty = exact_android::encode_http_requests(&[]).unwrap();
    assert_eq!(empty, 0u32.to_le_bytes());
    assert_eq!(decode_requests(&empty).unwrap(), []);

    // W1 seeds, each refused by the whole-frame read before any request is sent.
    let truncated = &frame[..frame.len() - 1];
    assert!(decode_requests(truncated)
        .unwrap_err()
        .contains("truncated"));
    let mut trailing = frame.clone();
    trailing.push(0);
    assert!(decode_requests(&trailing)
        .unwrap_err()
        .contains("past the last"));
    let mut big_endian = frame.clone();
    big_endian[..4].copy_from_slice(&2u32.to_be_bytes());
    assert!(decode_requests(&big_endian)
        .unwrap_err()
        .contains("truncated"));
    // The header count dropped from the first request: what follows no longer parses whole.
    let header_count_at = 4 + 8 + 4 + 4 + 4 + "https://shop.example/api?q=é".len();
    let mut dropped = frame.clone();
    dropped.drain(header_count_at..header_count_at + 4);
    assert!(decode_requests(&dropped).is_err());
    let mut corrupt = frame.clone();
    corrupt[4 + 8 + 4] = 0xFF;
    assert!(decode_requests(&corrupt).unwrap_err().contains("UTF-8"));
}

/// A window whose URL is refused says so, not that the plan was refused.
#[test]
fn a_window_names_which_step_refused_it() {
    let app = exact_android::window::AndroidApp::from_bytes(&plan("notes").unwrap()).unwrap();
    let viewport = Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    };
    let boot = |url: &str| {
        Session::new_in_app(
            &app,
            9,
            true,
            false,
            url,
            None,
            viewport,
            SafeAreaInsets::default(),
            FixedMeasure,
            || {},
        )
        .err()
    };
    assert_eq!(boot("/"), None);
    let err = boot("javascript:alert(1)").expect("a URL the router refuses");
    assert!(err.starts_with("the window refused to open"), "{err}");
}

/// An opaque panel drawn over live controls covers them: they stay reachable (no route made
/// them inert) but the view's accessibility tree, by the same rule, neither exposes nor
/// presses them. W1: a panel that is not opaque, or a rule that reads only inert flags,
/// leaves them uncovered.
#[test]
fn an_opaque_sibling_covers_the_live_controls_beneath_it() {
    let src = r##"
component App
  state covered = false
  action cover
    covered = true
  view
    column width="100%" height="100%" background-color="#f8fafc"
      row width="100%" height=60
        button press=cover width="50%" height=60 testId="cover"
          text "Cover"
        button press=cover width="50%" height=60 testId="beside"
          text "Beside"
      if covered
        column position="absolute" inset=0 background-color="#ffffff" testId="cover-panel"
          text "Panel" testId="panel-text"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    };
    let session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let mut p = Phone {
        session,
        mirror: Mirror::default(),
        app: "none",
    };
    p.pump();
    let cover = p.pressable("cover").unwrap();
    let beside = p.pressable("beside").unwrap();
    assert!(!p.mirror.covered(cover) && !p.mirror.covered(beside));
    p.press("cover").unwrap();
    let panel = p.node("cover-panel").expect("the panel is drawn");
    for id in [cover, beside] {
        assert!(!p.mirror.occluded(id), "no inert flag hides node {id}");
        assert!(p.mirror.covered(id), "node {id} is covered by the panel");
    }
    let text = p.node("panel-text").unwrap();
    assert!(!p.mirror.covered(text) && !p.mirror.covered(panel));

    // Seeds: a translucent panel covers nothing; the inert-only rule misses the cover.
    let mut seeded = p.mirror.clone();
    seeded.nodes.get_mut(&panel).unwrap().background = 0x80FF_FFFF;
    assert!(!seeded.covered(cover));
    assert!(
        p.mirror.reachable().contains(&cover),
        "inert flags alone expose it"
    );
}

#[test]
fn android_http_headers_aborts_open_pump_launch_requests_and_body_ceiling_1240_001() {
    assert_eq!(exact_android::BODY_CEILING, 1_048_576);
    let hdrs = vec![
        ("Cache-Control".into(), "max-age=60".into()),
        ("ETag".into(), "W/\"v1\"".into()),
    ];
    let frame = exact_android::encode_http_headers(&hdrs).unwrap();
    assert_eq!(exact_android::decode_http_headers(&frame).unwrap(), hdrs);
    assert!(exact_android::decode_http_headers(&frame[..frame.len() - 1]).is_err());

    // Header-preserving launch_requests includes custom-header GETs and apps/shop GraphQL POST!
    let keyed = contract::compile(
        r#"
type Row = {
  title: string,
}
source keyed() -> Row[]:
  url "https://items.example/keyed"
  header "X-Api-Key" "live"
component App:
  resource rows = keyed() as shape Row[] else empty()
  view:
    text "ok"
"#,
    )
    .unwrap();
    let full = exact_android::launch_requests(&keyed.encode(), "/");
    assert_eq!(full.len(), 1);
    assert!(full[0]
        .headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("x-api-key") && v == "live"));

    // Route navigation via open_url_at releases new route requests and cancels retired ones via take_aborted_http.
    let routed = contract::compile(
        r#"
routes nav:
  home "/" Home
  other "/other" Other
type Row = {
  title: string,
}
source a() -> Row:
  url "https://r.example/a"
source b() -> Row:
  url "https://r.example/b"
component App:
  resource ra = a() when top(nav).name == "home" as shape Row else empty()
  resource rb = b() when top(nav).name == "other" as shape Row else empty()
  view:
    main:
      outlet
component Home:
  view:
    text "h"
component Other:
  view:
    text "o"
"#,
    )
    .unwrap();
    let mut rs = exact_android::Session::boot(
        &routed.encode(),
        2,
        Viewport {
            width: 390.,
            height: 844.,
            font: 16.,
        },
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    let first = rs.take_http_requests();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].url, "https://r.example/a");
    assert!(rs.open_url_at("/other", 50));
    let aborted = rs.take_aborted_http();
    assert_eq!(
        aborted,
        vec![first[0].id],
        "navigating away must emit abort for in-flight request"
    );
    let next = rs.take_http_requests();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].url, "https://r.example/b");
}

#[test]
fn android_scene_commit_image_pipeline_and_disk_cache_invariants_hold_1240_003() {
    let store = include_str!("../app/src/main/java/exact/android/images/ImageStore.kt");
    let disk = include_str!("../app/src/main/java/exact/android/images/ImageDiskCache.kt");
    let stub = include_str!("../app/src/main/java/exact/android/ImageStoreStub.kt");
    let scene = include_str!("../app/src/main/java/exact/android/Scene.kt");
    let activity = include_str!("../app/src/main/java/exact/android/ExactActivity.kt");
    let demand = include_str!("../app/src/main/java/exact/android/SceneImageDemand.kt");
    let transport = include_str!("../app/src/main/java/exact/android/HttpTransport.kt");

    // Scene-commit trigger + pruned imageNodesByUrl + viewport visibility priority ranking.
    assert!(activity.contains("syncSceneImages()"));
    assert!(scene.contains("imageNodesByUrl.remove("));
    assert!(demand.contains("HTTP_PRIORITY_HIGH else HTTP_PRIORITY_NORMAL"));
    assert!(stub.contains("fun syncSceneNodes("));

    // Decoupled lookup + priority decode pools, size-bucketed LRU, onTrimMemory, safe ImageDecoder, 16 MiB ceiling.
    assert!(store.contains("lookupPool"));
    assert!(store.contains("decodePool"));
    assert!(store.contains("PriorityBlockingQueue"));
    assert!(store.contains("IMAGE_BODY_CEILING_BYTES"));
    assert!(store.contains("ALLOCATOR_SOFTWARE"));
    assert!(store.contains("MEMORY_POLICY_LOW_RAM"));
    assert!(store.contains("FIT_NONE"));
    assert!(store.contains("fun onTrimMemory("));
    assert!(transport.contains("http.maxConnections"));

    // Multi-session-safe .exic disk cache with RFC 9111 validation & 304 revalidation.
    assert!(disk.contains("EXIC"));
    assert!(disk.contains("STALE_WHILE_REVALIDATE"));
    assert!(disk.contains("mustRevalidate"));
    assert!(store.contains("If-None-Match"));
}
