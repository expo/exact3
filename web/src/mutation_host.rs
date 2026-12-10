//! The development host runtime: the host template of a development page, its reply hook,
//! and the omitted-style and member-target hooks it places in that template.
use super::*;
const MEMBER_TARGET: &str = "hostTargets[0][e.resource]";
pub(super) fn host_runtime(
    plan: &Plan,
    visit: bool,
    census: &Census,
    reply_cause: bool,
) -> Checked<String> {
    let window = crate::window_mode::enabled(plan);
    let modes = crate::mode::retained(plan);
    let leaves = modes && crate::leaf_updates::enabled(plan);
    let previous = if window {
        "hostStamp?.rows"
    } else {
        "hostStamp"
    };
    let result = if window { "rows" } else { "stamp" };
    let (commit, prepared, finish) = if window {
        ("  const mode=modeTurn,rowsAtCommit=prepared;hostCommit();\n  const present=(tuple=modeTuple)=>{\n", "rowsAtCommit", "};if(mode)mode.present=present;else present();\n")
    } else {
        ("  hostCommit();\n", "prepared", "")
    };
    let (mut stamp, selection) = if modes {
        (if leaves {
            format!("  const leaves=Array.from(leafPaint,([node,row])=>[node,hostModeEntries.get(node._row),row]);\n{commit}  const changed=hostModeChanged(leaves), next=hostModeStamp({prepared},{previous},true);\n  const {result}=changed&&next==={previous}?{{...next}}:next;\n")
        } else {
            format!("  const clean=typeof leafPaint==='undefined'||!leafPaint.size;\n{commit}  const {result}=hostModeStamp({prepared},{previous},clean);\n")
        }, "      const entry=hostSites[n.dataset.site],selection=n._row?.selection?JSON.parse(n._row.selection())[property]:undefined;\n")
    } else {
        (format!("  const stamp=JSON.stringify(prepared);\n{commit}"),
         "      const entry=hostSites[n.dataset.site],selection=n.dataset.selection?JSON.parse(n.dataset.selection)[property]:undefined;\n")
    };
    if window {
        stamp.push_str("  const stamp=rows===hostStamp?.rows&&tuple===hostStamp.mode?hostStamp:{rows,mode:tuple};\n");
    }
    let revision =
        format!("  if(stamp!==hostStamp){{hostStamp=stamp;hostAdvance();}}\n{finish}}};\n");
    let mut runtime = include_str!("host-dev-start.js").to_owned();
    runtime.push_str(&stamp);
    runtime.push_str(&revision);
    runtime.push_str(include_str!("host-edit.js"));
    runtime.push_str(include_str!("host-dev.js"));
    runtime.push_str(selection);
    runtime.push_str(include_str!("host-dev-style.js"));
    runtime.push_str(if census.session_selection {
        "  mounted:(sites,elements=[...r.querySelectorAll('[data-site]')])=>elements."
    } else {
        "  mounted:sites=>[...r.querySelectorAll('[data-site]')]."
    });
    runtime.push_str(include_str!("host-dev-mount.js"));
    runtime.push_str(&host_reply(include_str!("host-dev-end.js"), reply_cause)?);
    if census.session_selection {
        runtime.push_str(include_str!("host-dev-selection.js"));
    }
    if modes {
        if leaves {
            runtime.push_str(include_str!("host-mode-leaves.js"));
        }
        runtime.push_str(include_str!("host-mode-stamp.js"));
        runtime.push_str(if leaves {
            "    const entry=before?.fields===fields&&before.below===below?before:{fields,below};\n    hostModeEntries.set(row,Object.assign(entry,{row}));\n    return entry;\n"
        } else {
            "    if(before?.fields===fields&&before.below===below){before.row=row;return before;}\n    return {row,fields,below};\n"
        });
        runtime.push_str(include_str!("host-mode-stamp-end.js"));
        runtime.push_str(include_str!("host-mode-trace.js"));
        let tuple = if census.sites.iter().any(|site| site.get("tuple").is_some()) {
            "hostSites[node.dataset.site].tuple??"
        } else {
            ""
        };
        runtime.push_str(&format!("    const node=nodes[row.node], tuple={tuple}node.closest('[data-exact-mode]')?.dataset.exactMode;\n"));
        runtime.push_str(include_str!("host-mode.js"));
    }
    if crate::resource::sources::keyed(plan) {
        runtime = crate::active::events::replace_once(
            &runtime,
            MEMBER_TARGET,
            "hostTargets[0][resources[e.resource].family??e.resource]",
        )?;
    }
    if visit {
        for (anchor, replacement) in [
            ("commitView=()=>{", "commitView=visit=>{"),
            ("hostCommit();", "hostCommit(visit);"),
        ] {
            runtime = crate::active::events::replace_once(&runtime, anchor, replacement)?;
        }
    }
    if census.uses_omitted_style_reader() {
        runtime = omitted_style_runtime(&runtime)?;
    }
    if census
        .paint
        .as_ref()
        .is_some_and(|paint| paint.install_ranges)
    {
        runtime.push_str(include_str!("host-edit-ranges.js"));
        if census.editable_button_layout {
            runtime.push_str(include_str!("host-edit-layout.js"));
        }
    }
    Ok(runtime)
}

const STYLE_LOOKUP: &str = "const nodes=[...r.querySelectorAll('[data-site]')],number=n=>nodes.indexOf(n),numeric=/^(?:node )?([0-9]+)$/.exec(id);\n    const first=numeric&&Number(numeric[1])<=0xffffffff?nodes[Number(numeric[1])]:this.node(id);";
const STYLE_READ: &str = "const read=n=>{";

fn omitted_style_runtime(base: &str) -> Checked<String> {
    use crate::active::events::replace_once;
    let indexed = replace_once(
        base,
        STYLE_LOOKUP,
        r"hostStyleVisits=0;
    const nodes=hostMutations?hostNodes:[...r.querySelectorAll('[data-site]')];
    const number=n=>hostMutations?hostNumbers.get(n):nodes.indexOf(n),numeric=/^(?:node )?([0-9]+)$/.exec(id);
    hostStyleVisits++;
    const first=numeric&&Number(numeric[1])<=0xffffffff?nodes[Number(numeric[1])]:hostMutations?hostNamed.get(id):this.node(id);",
    )?;
    let mut indexed = replace_once(
        &indexed,
        STYLE_READ,
        "const read=n=>hostOmittedTrace(n,property,resolve(n));\n    const resolve=n=>{",
    )?;
    indexed.push_str(include_str!("host-style-index.js"));
    Ok(indexed)
}

#[test]
fn seeded_omitted_style_hooks_refuse_absent_and_duplicate_anchors() {
    let runtime = include_str!("host-dev.js");
    for anchor in [STYLE_LOOKUP, STYLE_READ] {
        for replacement in [String::new(), anchor.repeat(2)] {
            let seeded = runtime.replace(anchor, &replacement);
            assert_ne!(runtime, seeded);
            let refusal = omitted_style_runtime(&seeded).unwrap_err();
            assert!(refusal.contains(&format!("{anchor:?}")), "{refusal}");
        }
    }
}

#[test]
fn seeded_member_target_hooks_refuse_absent_and_duplicate_anchors() {
    let runtime = include_str!("host-dev.js");
    for changed in [
        runtime.replace(MEMBER_TARGET, ""),
        runtime.replace(MEMBER_TARGET, &MEMBER_TARGET.repeat(2)),
    ] {
        assert!(
            crate::active::events::replace_once(&changed, MEMBER_TARGET, "member-family")
                .unwrap_err()
                .contains(MEMBER_TARGET)
        );
    }
}

pub(super) fn host_reply(template: &str, reply_cause: bool) -> Checked<String> {
    let reply = if reply_cause {
        concat!(
            "(ticket,reply)=>{let refusal;reply.refused=error=>{refusal=error;};",
            "const replied=complete(capabilities.find(c=>c.ticket===ticket),reply);",
            "const commit=replied==='CommitRefused';",
            "if(!commit&&(replied!=='ReplyRefused'||!refusal))return replied;",
            "const error=commit?(refusal??turn.error):refusal;",
            "return {[commit?'reply_commit_refused':'reply_refused']:{cause:error.message??JSON.stringify(error)}};}"
        )
    } else {
        "(ticket,reply)=>complete(capabilities.find(c=>c.ticket===ticket),reply)"
    };
    crate::active::events::replace_once(template, "/*reply.host*/", reply)
}

pub(super) fn reply_recovery(
    template: &str,
    reply_source: bool,
    reply_cause: bool,
) -> Checked<String> {
    let recovery = "turn(apply({failure:['error',turn.error.message,'']}))";
    let observe = if reply_cause {
        "reply.refused?.(turn.error),"
    } else {
        ""
    };
    let with_verdict = format!("({observe}{recovery},verdict=result)");
    crate::active::events::replace_once(
        template,
        "/*reply.recovery*/",
        if reply_source {
            &with_verdict
        } else {
            recovery
        },
    )
}

// Local turns omit delivery and scheduling from the same turn template.
pub(super) const DELIVERY_MARKERS: [&str; 3] = ["/*delivery{*/", "/*}else{*/", "/*}delivery*/"];

#[cfg(test)]
pub(crate) fn transaction_template(source: &str, local: bool) -> Checked<String> {
    transaction_with_requests(
        &reply_recovery(source, true, false)?,
        local,
        false,
        None,
        false,
        false,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn transaction_with_requests(
    source: &str,
    local: bool,
    launch: bool,
    startup: Option<crate::routes::requests::Startup>,
    normalized: bool,
    keyed: bool,
    keep_headers: bool,
    drawing_runtime: Option<(&str, bool)>,
) -> Checked<String> {
    if DELIVERY_MARKERS
        .iter()
        .any(|marker| source.matches(marker).count() != 30)
    {
        return Err("Restore the delivery alternatives in the transaction template".into());
    }
    let source = crate::drawing::turn(source, drawing_runtime)?;
    let source = crate::routes::requests::wire_transport(
        &source,
        launch,
        startup,
        normalized,
        keyed,
        keep_headers,
    )?;
    let source = if local {
        crate::active::events::replace_once(&source, crate::resource::sources::GATES_END, "")?
    } else {
        source
    };
    Ok(crate::routes::select_template(&source, "delivery", !local))
}

#[cfg(test)]
pub(crate) fn full_transaction() -> String {
    transaction_template(include_str!("mutation.js"), false).unwrap()
}
