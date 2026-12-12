//! The cold activation and its handoff to the continuation.
use super::{codes, handlers, top};
use super::{literal, Document};
use crate::{active, census::Census, plan::Plan, projection, resource};
use exact_core_engine::DevStyleSnapshot;
use exact_plan::Opcode;
use std::collections::BTreeSet;
use std::{cell::OnceCell, collections::BTreeMap};

const URL_BINDINGS: &str = "routeRows,paramNames,routePathname,routeURL,urlEncode";

pub(super) fn digest(path: &str) -> &str {
    path.trim_start_matches("regions/").trim_end_matches(".js")
}

pub(super) fn sri(path: &str) -> String {
    format!(
        "sha256-{}=",
        digest(path).replace('-', "+").replace('_', "/")
    )
}

pub(super) fn verified(path: &str) -> String {
    format!(
        "verifiedRegion({},{})",
        resource::quote(path),
        resource::quote(&sri(path))
    )
}

pub(super) const VERIFY: &str = include_str!("region-verified.js");
/// The name a boot that opens a press loader binds its address to, in the first statement of
/// its script, where the host reads it; the boot opens the loader only through this name.
pub(super) const PRESS: &str = "regionPress";
pub(super) const REFUSED: &str = "error=>console.error(error)";

/// The shared URL module: the route URL code, the integrity of each region module, the
/// verifying loader and, for documents without a press loader, the door. It begins with the
/// continuation its integrity table admits, which its door opens; the host reads it there.
pub(super) fn module(
    url: &str,
    continuation: &str,
    integrity: &std::collections::BTreeMap<&str, String>,
    loader: Option<&str>,
) -> String {
    let continuation = super::continuation_declaration(continuation);
    let integrity = serde_json::to_string(integrity).unwrap();
    let verify: String = include_str!("region-integrity.js")
        .lines()
        .map(str::trim)
        .collect();
    let open = loader.map_or_else(String::new, |loader| {
        format!("export function open(r,regionState){{{loader}}}")
    });
    format!("{continuation}{url}export {{{URL_BINDINGS}}};const regionIntegrity={integrity};{verify}{open}")
}

pub(super) struct Map {
    pub(super) markup: String,
    digest: String,
}

impl Map {
    pub(super) fn new(integrity: impl serde::Serialize, url_module: Option<&str>) -> Self {
        let mut imports = serde_json::json!({"regions/": "/regions/"});
        if let Some(module) = url_module {
            imports["regions/url"] = format!("/{module}").into();
        }
        let map = serde_json::json!({"imports": imports, "integrity": integrity}).to_string();
        let map = crate::sanitize::escape_inline_script(&map);
        let digest = crate::chunk_api::inline_digest(map.as_bytes());
        let mut markup = String::from("<script type=\"importmap\">");
        markup.push_str(&map);
        markup.push_str("</script>");
        Self { markup, digest }
    }

    pub(super) fn attach(&self, maps: &mut crate::chunk_api::ImportMap, file: &str, start: usize) {
        maps.insert(
            file.to_owned(),
            (start..start + self.markup.len(), self.digest.clone()),
        );
    }
}

pub(super) struct ColdScript {
    pub(super) code: String,
    pub(super) module_url: bool,
}

impl ColdScript {
    pub(super) fn inline(code: String) -> Self {
        Self {
            code,
            module_url: false,
        }
    }

    pub(super) fn install(
        mut self,
        html: &mut Vec<u8>,
        import_map: &mut crate::chunk_api::ImportMap,
        file: &str,
        activation: std::ops::Range<usize>,
        map: &Map,
        shared_url: Option<&str>,
        press: Option<&str>,
    ) {
        let press = press.map_or_else(String::new, |path| {
            format!("const {PRESS}={};", resource::quote(path))
        });
        if self.module_url {
            map.attach(import_map, file, activation.start);
            let verified = verified(shared_url.expect("A shared cold boot needs its URL module"));
            let load =
                format!("{verified}.then(regionModules=>{{const {{{URL_BINDINGS}}}=regionModules;");
            let close = format!("}},{REFUSED});</script>");
            html.splice(
                activation,
                map.markup.bytes()
                    .chain("<script type=\"module\" data-exact-region-boot>".bytes())
                    .chain(press.bytes())
                    .chain(VERIFY.bytes())
                    .chain(load.bytes())
                    .chain("const regionScript=document.querySelector('body > script[data-exact-region-boot]');regionScript.previousElementSibling.remove();".bytes())
                    .chain(self.code.bytes())
                    .chain(close.bytes()),
            );
        } else {
            // The host requires a recorded policy for every boot of a shared publication.
            const OPEN: &str = "<script>";
            assert!(
                self.code.starts_with(OPEN),
                "An inline cold boot opens its script"
            );
            let open = match shared_url {
                Some(_) => "<script data-exact-region-boot>",
                None => OPEN,
            };
            self.code
                .replace_range(..OPEN.len(), &format!("{open}{press}"));
            self.code.push_str("})();</script>");
            let start = activation.start + self.code.len();
            map.attach(import_map, file, start);
            html.splice(activation, self.code.bytes().chain(map.markup.bytes()));
        }
    }
}

pub(super) fn cold_entry(press: bool) -> &'static str {
    if press {
        ""
    } else {
        ",entry:location.pathname+location.search"
    }
}

#[derive(Default)]
pub(super) struct Prelude {
    full: OnceCell<String>,
    parameters: OnceCell<BTreeMap<String, usize>>,
}

impl Prelude {
    fn timer_route(&self, plan: &Plan, index: usize) -> String {
        let row = &plan.routes[index];
        let names = plan
            .str(row.pattern)
            .split('/')
            .filter_map(|p| p.strip_prefix(':'))
            .collect::<Vec<_>>();
        let parameters = self.parameters.get_or_init(|| {
            let mut seen = BTreeSet::new();
            crate::routes::path_parameter_names(plan, |name| seen.insert(name))
                .into_iter()
                .enumerate()
                .map(|(i, name)| (name.to_owned(), i))
                .collect()
        });
        let mut entry = format!("const coldParams=Array({}).fill('');", parameters.len());
        for name in &names {
            entry.push_str(&format!(
                "coldParams[{}]=d.params[{}];",
                parameters[*name],
                resource::quote(name)
            ));
        }
        crate::routes::emit_url_rows(
            plan,
            vec![crate::routes::url_row(plan, &row)],
            &names,
            row.notfound,
        ) + OPEN_URL
            + &entry
            + "const routeTop=()=>[0,d.row.name,d.url,'',coldParams,''];let nav;"
    }
}

const OPEN_URL: &str = "let d;try{d=routeURL(location.pathname+location.search,true);}catch(refusal){r.textContent=JSON.stringify(refusal);return;}";

pub(super) fn dynamic(
    plan: &Plan,
    runner: Option<&DevStyleSnapshot>,
    dynamic_url: bool,
    timers: &[usize],
    census: &Census,
    press: bool,
    document: &Document,
    shared_prelude: &Prelude,
    shared_route: Option<usize>,
) -> Result<ColdScript, String> {
    let emit = |local| {
        emit(
            plan,
            runner,
            dynamic_url,
            timers,
            census,
            press,
            document,
            shared_prelude,
            shared_route,
            local,
        )
    };
    // A local opening holds its own route's row. A link whose href the view resolves at
    // run time needs every row, so its document is emitted again with the whole table.
    match emit(true)? {
        (_, true) => Ok(emit(false)?.0),
        (script, false) => Ok(script),
    }
}

/// The cold script, and whether it resolves a route href with only a local route row.
fn emit(
    plan: &Plan,
    runner: Option<&DevStyleSnapshot>,
    dynamic_url: bool,
    timers: &[usize],
    census: &Census,
    press: bool,
    document: &Document,
    shared_prelude: &Prelude,
    shared_route: Option<usize>,
    local: bool,
) -> Result<(ColdScript, bool), String> {
    let mut cold_plan = plan.select_timers(timers);
    crate::control::admission::hand(plan, &cold_plan);
    cold_plan.facts.route_arms = plan.facts.route_arms.clone();
    cold_plan
        .facts
        .authored_tab_keys
        .clone_from(&plan.facts.authored_tab_keys);
    cold_plan.facts.cold_region = Some(crate::plan::ColdRegion {
        prelude: String::new(),
        has_url: dynamic_url || census.literal_regions,
        module_url: false,
        slots: Vec::new(),
    });
    let mut lowered = codes(&cold_plan);
    lowered.extend(resource::outlet_key(&cold_plan));
    // Validation can run an unread derive after a visible action writes one of its inputs.
    if crate::bindings::selection(&cold_plan).0 {
        for (id, derive) in cold_plan.derives.iter().enumerate() {
            if crate::derive::validates(&cold_plan, id as u32) {
                lowered.push(derive.body);
            }
        }
    }
    let has_url = dynamic_url
        || lowered
            .iter()
            .any(|&code| crate::url_inputs::reads(&cold_plan, code, false).is_some());
    // A literal region reads its address from its own opening, as its entry.
    let reads_url = dynamic_url || has_url && !census.literal_regions;
    let module_url = shared_route.is_some() && reads_url && timers.is_empty();
    let local_url = shared_route.filter(|_| local && !module_url);
    #[cfg(test)]
    let local_url = local_url.filter(|_| !plan.facts.publication_work.inline_timer_tables);
    let mut prelude = if reads_url {
        let split = crate::routes::split::active(plan, census);
        let cover = || {
            crate::output::covering_script_if(
                crate::routes::joined(plan) && !split,
                crate::output::plan_has_tabpanel(plan),
            )
        };
        if let Some(index) = local_url {
            cover() + &shared_prelude.timer_route(plan, index)
        } else {
            let mut prelude = if module_url {
                cover()
            } else {
                shared_prelude
                    .full
                    .get_or_init(|| crate::routes::prelude(plan, false, split))
                    .clone()
            };
            prelude.push_str(OPEN_URL);
            prelude.push_str("const routeTop=()=>[0,d.row.name,d.url,'',paramNames.map(n=>d.params[n]||''),''];let nav;");
            prelude
        }
    } else {
        let mut entry = String::new();
        exact_data_seam::encoding::value_json(
            &top(runner.ok_or("Missing cold route settlement")?)?,
            &mut entry,
        );
        let entry = crate::sanitize::escape_inline_script(&entry);
        if census.literal_regions {
            format!(
                "{}const routeEntry={entry};routeEntry[2]=coldAddress.url;const routeTop=()=>routeEntry;let nav;",
                literal::opening(plan)
            )
        } else {
            format!("const routeEntry={entry};const routeTop=()=>routeEntry;let nav;")
        }
    };
    prelude.push_str(&crate::admission::clock::cold_origin(plan, timers));
    let reached = active::walk(&cold_plan, lowered)
        .into_iter()
        .filter(|i| matches!(i.op, Opcode::LoadSlot | Opcode::StoreSlot))
        .map(|i| i.args[0] as u32)
        .filter(|id| Some(exact_plan::SlotsId(*id)) != plan.router)
        .collect::<BTreeSet<_>>();
    let cold = cold_plan.facts.cold_region.as_mut().unwrap();
    cold.prelude = prelude;
    cold.has_url = has_url || census.literal_regions;
    cold.module_url = module_url;
    cold.slots = reached.into_iter().collect();
    let mut local = Census::default();
    #[cfg(test)]
    {
        local.publication_work = census.publication_work.clone();
    }
    local.length_stops = census.length_stops.clone();
    local.title.clone_from(&census.title);
    local.literal_regions = census.literal_regions;
    // Both openings share the continuation, so empty route guards have no cold work.
    local.shared_region_url = shared_route.is_some() && reads_url;
    local.row_markup.clone_from(&census.row_markup);
    local.scheme_cookie.clone_from(&census.scheme_cookie);
    let mut page = projection::Page::default();
    page.cold = document.cold;
    page.deferred_href = document.deferred_href;
    crate::routes::script(&cold_plan, &mut page, &mut local)?;
    crate::control::activate(&cold_plan, &mut page)?;
    projection::nodes::runtime(&cold_plan, &mut page.activation, false)?;
    crate::markup::row::finish(&mut local, &mut page);
    if census.literal_regions && !local.refusals.is_empty() {
        return Err("A literal cold region did not emit".into());
    }
    let body = page
        .activation
        .strip_prefix("<script>(()=>{")
        .and_then(|s| s.strip_suffix("})();</script>"))
        .ok_or("cold region wrapper")?;
    let mut bridge = resource::slots(&cold_plan)
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let target = resource::slots(plan)
                .binary_search(id)
                .expect("cold slot belongs to the plan");
            format!("Object.defineProperty(regionState.slots,{target},{{get:()=>s{i}}});")
        })
        .collect::<String>();
    let mut retire = "hidden=true;".to_owned();
    if !timers.is_empty() {
        bridge.push_str(&crate::admission::clock::handoff(timers));
        retire.push_str(crate::admission::clock::retire(
            timers.iter().any(|&i| plan.timers[i].frame),
        ));
    }
    if let Some(hooks) = &page.control_hooks {
        retire.push_str(hooks.retire());
    }
    if crate::control::admission::outside(&cold_plan)
        || handlers(&cold_plan).contains(&exact_plan::EventKind::Submit)
    {
        retire.push_str("r.removeEventListener('submit',regionState.submit);");
    }
    let entry = cold_entry(press);
    let opening = if module_url {
        ""
    } else {
        crate::expr::SCRIPT_START
    };
    let script = ColdScript {
        code: format!("{opening}const regionState={{slots:[]{entry}}};{body}{bridge}regionState.retire=()=>{{{retire}}};"),
        module_url,
    };
    Ok((
        script,
        local_url.is_some() && (page.route_href || cold_plan.facts.route_href.get()),
    ))
}
