//! Single DOM property write templates for managed controls (LLP 1172.011.000, LLP 1210.004 D1).
//! Every emitted `.value =`, `.checked =`, and `.selectedIndex =` DOM write lives under
//! `web/src/control/`.

pub(super) const RANGE_INITIAL: &str =
    "const copy=n.cloneNode();copy.value=copy.defaultValue;return copy.value;";

pub(super) const CHECKED_REPAIR: &str =
    "if(n.type==='checkbox'){if(write||n.checked!==n.model){n.checked=n.model;n._shown=null;}return}";

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_value(
    other_rows: bool,
    values: bool,
    textarea_writer: bool,
    unbound_text: bool,
    readonly_adopt: bool,
    bound: &str,
    clear_end: &str,
    force: &str,
    range: &str,
    shown: &str,
) -> String {
    let write_value = if textarea_writer {
        "if(n.localName==='textarea')writeTextarea(n,n.model);else n.value=n.model;"
    } else {
        "n.value=n.model;"
    };
    if !other_rows {
        if textarea_writer {
            let unbound = if unbound_text {
                "if(n.model===undefined)return;"
            } else {
                ""
            };
            format!("{unbound}if(n.value!==n.model){{{clear_end}{write_value}}}")
        } else if readonly_adopt {
            format!("if({bound}(write&&n.readOnly||n.value!==n.model)){{n.value=n.model;}}")
        } else {
            format!("if({bound}n.value!==n.model){{{clear_end}n.value=n.model;}}")
        }
    } else if values {
        format!(
            "if({bound}({force}n.value!==(n._painted??n.model))){{{clear_end}{write_value}{range}{shown}}}"
        )
    } else {
        String::new()
    }
}
