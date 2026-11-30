//! Border boxes and integer scroll extents of text-free, unfragmented grid controls.
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

pub fn page(markup: &str, before_read: &str) -> String {
    format!(
        r#"<!doctype html><meta charset=utf-8><style>body{{margin:0}}</style><body>{markup}<script>
const script = document.currentScript;
script.remove();
if (document.body.textContent.length) throw Error("expected empty boxes");
{before_read}
const rows = Array.from(document.querySelectorAll("[data-box]"), (box, i) => {{
    if (+box.dataset.box !== i || box.getClientRects().length !== 1) throw Error("expected one rectangle per box in order");
    const r = box.getBoundingClientRect();
    const units = [r.x, r.y, r.width, r.height].map(v => v * 64);
    if (!units.every(Number.isSafeInteger)) throw Error("expected layout units");
    return [...units, box.scrollWidth, box.scrollHeight];
}});
const output = document.createElement("pre");
output.id = "readings";
output.textContent = JSON.stringify(rows);
document.body.replaceChildren(output);
</script>"#
    )
}

pub fn read(page: &str) -> Vec<[i32; 6]> {
    let runner = Path::new(env!("CARGO_MANIFEST_DIR")).join("../parity/browser-page.mjs");
    let mut child = Command::new("bun")
        .arg(runner)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(page.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "pinned browser failed");
    serde_json::from_slice(&output.stdout).unwrap()
}
