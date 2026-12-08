// The plan interface can carry native properties on a hatched node even
// when the current Contract surface generates those rows only for module views.
use crate::{census::Census, prepare_checked, Build, Prepared};
use exact_kernel::PropId;
use exact_plan::{asm::Asm, builder::PlanBuilder};

const NATIVE_WORD: &str = "native-fixture-prop";
const NATIVE_VALUE: &str = "native-fixture-value";

fn read_publication(product: &Prepared) -> Result<(), &'static str> {
    let ships = |needle: &str| {
        product.files.values().any(|bytes| {
            bytes
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
        })
    };
    if ships(NATIVE_WORD) || ships(NATIVE_VALUE) {
        return Err("native-only row ships");
    }
    if !ships("data-tone=\"web\"") || !ships(">authored child<") {
        return Err("authored attributes and children survive");
    }
    Ok(())
}

#[test]
fn seeded_native_only_rows_are_neither_evaluated_nor_published() {
    for development in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        // The publisher refuses sources outside the app's canonical directory.
        let root = temp.path().canonicalize().unwrap();
        let app = root.join("app");
        std::fs::create_dir(&app).unwrap();
        std::fs::write(
            app.join("app.json"),
            r#"{
            "name":"Hatch props",
            "app":{"id":"dev.exact.fixture.hatch-props","name":"Hatch props"},
            "data":["tone"], "hatches":{"pane-adapter":["ios"]}
        }"#,
        )
        .unwrap();
        let entry = app.join("app.contract");
        std::fs::write(
            &entry,
            r#"component App
  state tone = "web"
  action change
    tone = "updated"
  view
    section hatch="pane-adapter" title="native row slot" data-tone=tone
      button press=change
        text "authored child"
"#,
        )
        .unwrap();
        let (plan, source) = contract::compile_path_mapped(&entry).unwrap();
        let title = plan
            .bindings
            .iter()
            .position(|b| b.id == PropId::Title as u16)
            .unwrap();
        let mut builder = PlanBuilder::from_plan(plan);
        let word = builder.str(NATIVE_WORD);
        let title_word = builder.str("native-title");
        let value = builder.str(NATIVE_VALUE);
        let mut native = Asm::new();
        native
            .str(word)
            .bool(true)
            .field(0)
            .str(title_word)
            .str(value)
            .native_props(2);
        let body = builder.code(native);
        let mut plan = builder.finish().unwrap();
        let binding = &mut plan.bindings.to_mut()[title];
        binding.id = PropId::NativeViewProps as u16;
        binding.expr = body;
        plan.validate().unwrap();
        let unfiltered = crate::projection::boot(plan.clone(), "/").unwrap();
        assert!(
            unfiltered
                .journal()
                .any(|line| line.contains("TypeMismatch")),
            "the unfiltered binding must actually trap"
        );
        let mut overlay = crate::plan::WebOverlay::default();
        super::omit_native_hatch_props(&plan, &mut overlay);
        let host_plan = overlay.effective(&plan).into_owned();
        let settled = crate::projection::boot(host_plan, "/").unwrap();
        assert!(!settled.journal().any(|line| line.contains("TypeMismatch")));
        let options = Build {
            app,
            out: root.join("site"),
            development,
            fragment: None,
        };
        let mut product = prepare_checked(&options, &mut Census::default(), Some(&(plan, source)))
            .unwrap_or_else(|findings| panic!("{findings:?}"));
        assert_eq!(read_publication(&product), Ok(()));
        let html = product.files.get_mut("index.html").unwrap();
        let escaped =
            serde_json::to_string(&serde_json::json!({(NATIVE_WORD):NATIVE_VALUE})).unwrap();
        html.extend_from_slice(
            format!("<script type=\"application/json\">{escaped}</script>").as_bytes(),
        );
        assert_eq!(read_publication(&product), Err("native-only row ships"));
    }
}
