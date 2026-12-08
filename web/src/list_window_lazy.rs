//! Lazy virtualized row materialization and same-frame slot recycling helpers.
use crate::list_window::{Selection, Window};
use crate::plan::Plan;
use exact_kernel::{NodeType, PropId};
use exact_plan::{BindingKind, EventKind, NodesId, NodesRow, Opcode};

pub(super) struct LazyParts {
    pub recycle_selection: &'static str,
    pub close_scopes: String,
    pub discover_open: &'static str,
    pub discover_close: &'static str,
    pub slot_scope_drop: &'static str,
    pub clear_stub: &'static str,
    pub leave_slot: String,
    pub enter_slot: String,
    pub pool_drain: &'static str,
    pub drop_node_scope: &'static str,
    pub patch_runtime: String,
    pub slot_item: String,
    pub lazy_runtime: String,
}

pub(super) fn classify(
    plan: &Plan,
    arm: exact_plan::ArmsId,
    row: &NodesRow,
    root: usize,
    region: &exact_plan::RegionsRow,
    fragments: bool,
    patch_items: bool,
    descendants: &impl Fn(
        &Plan,
        Option<NodesId>,
        Option<exact_plan::ArmsId>,
        u32,
        &dyn Fn(&NodesRow, u32) -> bool,
    ) -> bool,
) -> (bool, bool, bool) {
    let root_id = NodesId(root as u32);
    let parent = Some(root_id);
    let row_arm = plan.node_arm(root_id);
    let composite = descendants(plan, parent, row_arm, 0, &|_, _| true)
        || !plan
            .plan_view()
            .node_and_region_indices(parent, row_arm)
            .1
            .is_empty();
    let lazy = !fragments && composite && !arm_has_owned(plan, arm);
    let has_special = |node: &NodesRow, _: u32| {
        !matches!(
            NodeType::from_wire(node.node_type),
            Some(NodeType::View | NodeType::Text | NodeType::Pressable | NodeType::Image)
        ) || node.handlers.len > 1
            || node
                .handlers
                .iter()
                .any(|h| !matches!(plan.handler(h).event, EventKind::Press))
            || crate::active::events::form(plan, node)
            || plan.facts.drawings.admits(plan, node)
            || node.bindings.iter().any(|b| {
                let b = plan.binding(b);
                b.kind == BindingKind::Prop
                    && (b.id == PropId::Autofocus as u16 || b.id == PropId::Mode as u16)
            })
    };
    let recycle = lazy
        && patch_items
        && !has_special(row, 0)
        && !descendants(plan, parent, row_arm, 0, &has_special);
    let item_only_key = [
        Opcode::LoadSlot,
        Opcode::LoadResource,
        Opcode::LoadDerive,
        Opcode::LoadBound,
    ]
    .into_iter()
    .all(|op| crate::active::access(plan, region.key, op).is_empty());
    (lazy, recycle, item_only_key)
}

fn arm_has_owned(plan: &Plan, root: exact_plan::ArmsId) -> bool {
    let under = |mut owner: Option<exact_plan::ArmsId>| {
        while let Some(id) = owner {
            if id == root {
                return true;
            }
            owner = plan.region_arm(plan.arm(id).region);
        }
        false
    };
    plan.slots.iter().any(|s| under(s.owner))
}

pub(super) fn lazy_parent(
    plan: &Plan,
    parent: Option<NodesId>,
    has_outlet: bool,
) -> Option<Window> {
    let p = parent?;
    if has_outlet && crate::resource::navigation_shell(plan, p) {
        return None;
    }
    crate::list_window::pitch(plan, p).filter(|w| w.lazy)
}

pub(super) fn parts(
    development: bool,
    selection: Selection,
    mixed_items: bool,
    mixed_recycle: bool,
    (scoped, qualified_keys, scoped_ids): (bool, bool, bool),
) -> Result<LazyParts, String> {
    let counter = |body| if development { body } else { "" };
    let measured = |body| if selection.estimated() { body } else { "" };
    let recycle_guard = if mixed_recycle { "state.recycle&&" } else { "" };
    let lazy_scoped = selection.lazy && scoped;
    let slot_scope_drop = if lazy_scoped {
        "if(slot._windowScope){scopeRetire(slot._windowScope,null);slot._windowScope=null;}"
    } else {
        ""
    };
    let drop_node_scope = if lazy_scoped {
        "if(node._windowScope){scopeRetire(node._windowScope,null);node._windowScope=null;}"
    } else {
        ""
    };
    let close_scopes = format!(
        "{}{}",
        if lazy_scoped {
            "for(const s of state.slots.values())if(s._windowScope){scopeRetire(s._windowScope,null);s._windowScope=null;}"
        } else {
            ""
        },
        if selection.recycle {
            "state.pool.length=0;"
        } else {
            ""
        }
    );
    let clear_stub = if selection.lazy {
        "windowClearStub(state.rows?.[i]);"
    } else {
        ""
    };
    let leave_slot = if selection.recycle {
        let work_leave =
            counter("const work=state.node.windowRowWork;work.positions++;work.removed++;");
        let unobs = measured("state.observer?.unobserve(s);");
        let s_scope = if lazy_scoped {
            "if(s._windowScope){scopeRetire(s._windowScope,null);s._windowScope=null;}"
        } else {
            ""
        };
        format!(
            "const s=slots.get(i);if(s&&{recycle_guard}s.firstElementChild){{{work_leave}{s_scope}{unobs}s.remove();slots.delete(i);s._windowItem=null;windowClearStub(state.rows?.[i]);state.pool.push(s);}}else windowRemoveSlot(state,i,s);"
        )
    } else {
        "windowRemoveSlot(state,i,slots.get(i));".into()
    };
    let enter_slot = if selection.recycle {
        format!(
            "let slot;if({recycle_guard}state.pool.length)slot=windowTakePool(state.pool,state,i);else{{const fragment=document.createDocumentFragment();patch(fragment,[windowSlot(state,i)]);slot=fragment.firstElementChild;}}"
        )
    } else {
        "const fragment=document.createDocumentFragment();patch(fragment,[windowSlot(state,i)]);const slot=fragment.firstElementChild;".into()
    };
    let patch_runtime = if selection.patch_items {
        crate::control_emission::parts(
            include_str!("list-window-patch.js"),
            &[(
                "patch-resolve",
                if selection.lazy {
                    "row=windowResolve(slot,row);"
                } else {
                    ""
                },
            )],
        )?
    } else {
        String::new()
    };
    let slot_children = if selection.lazy {
        "children:[windowResolve(null,row)]"
    } else {
        "children:[row]"
    };
    let slot_item = if mixed_items {
        format!("...(state.patchItems?{{windowItem:row}}:{{{slot_children}}})")
    } else if selection.patch_items {
        "windowItem:row".into()
    } else {
        slot_children.into()
    };
    let lazy_runtime = if selection.lazy {
        let reuse = if selection.recycle {
            include_str!("list-window-reuse.js")
        } else {
            ""
        };
        crate::control_emission::parts(
            include_str!("list-window-lazy.js"),
            &[
                (
                    "lazy-prefix",
                    if qualified_keys {
                        "const pre=parentKey&&parentKey!=='[]'?parentKey.slice(0,-1)+',['+regionId+',':'[['+regionId+',';"
                    } else {
                        "const pre='r'+regionId+':';"
                    },
                ),
                (
                    "lazy-key",
                    if qualified_keys {
                        "nodeKey+pre+JSON.stringify(rk)+']]'"
                    } else {
                        "nodeKey+pre+rk"
                    },
                ),
                (
                    "lazy-scope-open",
                    if scoped {
                        "const prev=routeSeen,scope=scopeNew();routeSeen=scope;"
                    } else {
                        ""
                    },
                ),
                (
                    "lazy-ids-open",
                    if scoped_ids { "$ids.push(rk);" } else { "" },
                ),
                (
                    "lazy-ids-close",
                    if scoped_ids { "$ids.pop();" } else { "" },
                ),
                (
                    "lazy-scope-close",
                    if scoped {
                        "routeSeen=prev;row._scope=scope;"
                    } else {
                        ""
                    },
                ),
                (
                    "lazy-scope-sync",
                    if scoped {
                        "if(slot&&slot._windowScope!==row._scope){scopeRetire(slot._windowScope,row._scope);slot._windowScope=row._scope;}"
                    } else {
                        ""
                    },
                ),
                (
                    "lazy-stub-clear",
                    if scoped { "row._scope=null;" } else { "" },
                ),
                ("lazy-reuse", reuse),
            ],
        )?
    } else {
        String::new()
    };
    Ok(LazyParts {
        recycle_selection: if mixed_recycle {
            "recycle:row.windowRecycle,pool:[],"
        } else if selection.recycle {
            "pool:[],"
        } else {
            ""
        },
        close_scopes,
        discover_open: if !development && selection.lazy {
            "if(!(rows._same&&before._same===rows._same)){"
        } else {
            ""
        },
        discover_close: if !development && selection.lazy {
            "}"
        } else {
            ""
        },
        slot_scope_drop,
        clear_stub,
        leave_slot,
        enter_slot,
        pool_drain: if selection.recycle {
            "while(state.pool.length>6)patch(state.pool.pop(),[]);"
        } else {
            ""
        },
        drop_node_scope,
        patch_runtime,
        slot_item,
        lazy_runtime,
    })
}

#[cfg(test)]
mod tests {
    use crate::plan::Plan;

    #[test]
    fn stateless_virtual_list_admits_lazy_and_recycle_while_controls_refuse_recycle() {
        let routed = r##"
routes nav
  tab feed "/"
  tab other "/other"
  notfound

shape Item
  id: string
  title: string

source fetchItems() as shape Item[100]
  url "http://127.0.0.1:8787/items"

component App
  resource items = fetchItems() as shape Item[100] else empty()
  state liked = "|"
  action toggle(id: string)
    liked = liked == "|" ? `|${id}|` : "|"
  view
    column width="100%" height="100%"
      list virtualized=true flex=1 min-height=0 width="100%" estimated-item-height=120 listStyle="none" testId="list"
        for item in items key=item.id
          Row(item=item, active=liked.includes(item.id), onToggle=toggle)

component Row
  props
    item: Item
    active: bool
    onToggle: action
  view
    column width="100%" padding=8
      text item.title
      button appearance="none" press=onToggle(item.id)
        text (active ? "On" : "Off")
"##;
        let compiled = contract::compile(routed).unwrap();
        let plan = Plan::new(&compiled);
        let list_id = plan
            .nodes
            .iter()
            .enumerate()
            .find_map(|(i, _)| {
                crate::list_window::pitch(&plan, exact_plan::NodesId(i as u32)).map(|w| (i, w))
            })
            .expect("window admitted");
        assert!(
            list_id.1.lazy,
            "stateless virtualized list must be lazy (fragments={}, slots={:?}, derives={:?})",
            list_id.1.fragments,
            plan.slots.iter().map(|s| s.owner).collect::<Vec<_>>(),
            plan.derives.iter().map(|d| d.owner).collect::<Vec<_>>(),
        );
        assert!(
            list_id.1.recycle,
            "control-free row must admit slot recycling"
        );
        assert!(list_id.1.item_only_key, "item.id key must be item-only");

        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let out = dir.path().join("out");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("app.contract"), routed).unwrap();
        std::fs::write(
            app.join("app.json"),
            r#"{"name":"Lazy","app":{"id":"dev.exact.lazy","name":"Lazy"}}"#,
        )
        .unwrap();
        let env = crate::build(&crate::Build {
            app,
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(env.exit_code, 0, "build failed: {env:?}");
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(
            html.contains("windowEach("),
            "emitted HTML must use lazy windowEach"
        );
        assert!(
            html.contains("windowTakePool("),
            "emitted HTML must include slot recycler"
        );

        // Seeded check: adding a native checkbox control disables slot recycling while keeping lazy evaluation.
        let with_control = routed.replace(
            "text item.title",
            "input type=\"checkbox\" checked=active aria-label=\"Check\"\n      text item.title",
        );
        let c2 = contract::compile(&with_control).unwrap();
        let p2 = Plan::new(&c2);
        let w2 = p2
            .nodes
            .iter()
            .enumerate()
            .find_map(|(i, _)| crate::list_window::pitch(&p2, exact_plan::NodesId(i as u32)))
            .expect("window admitted with control");
        assert!(w2.lazy, "control row still admits lazy evaluation");
        assert!(!w2.recycle, "control row must refuse slot recycling");
    }
}
