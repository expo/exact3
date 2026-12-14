//! The development side table joins the session's inspected node to its compiler site.
use super::*;
use exact_engine_api::Site;
use exact_session_host::{Located, SourcePosition};

fn failure(why: impl Into<String>) -> Diagnostic {
    explained(ids::SESSION_REFUSED, why)
}

fn ios(host: Option<&str>) -> bool {
    host.and_then(|host| host.split('#').next()) == Some("ios")
}

pub(super) fn site(
    r: &Request,
    client: &Client,
    subject: &selection::Subject,
) -> Result<(String, Site, crate::authored::Sources), Diagnostic> {
    let selected = subject.source(&r.cwd)?;
    let (file, site, revision) = match r.host {
        Some(host) if host.split('#').next() == Some("web") && r.target.is_some() => {
            match on(client, host, Record::PublishedSite(subject.address.clone()))? {
                Hosted::PublishedSite {
                    file,
                    site,
                    source_revision,
                } => (file, site, Some(source_revision)),
                answer => return Err(other(answer)),
            }
        }
        Some(host) => match on(client, host, subject.host_read(None))? {
            Hosted::Inspected { file, site } => (file, site, None),
            answer => return Err(other(answer)),
        },
        None if r.target.is_some() => {
            let (file, site, revision) = ask(
                client,
                Op::PublishedSite(subject.address.clone()),
                pick!(Answer::PublishedSite, site => site),
            )?
            .map_err(|error| explained(ids::SESSION_NO_TARGET, error))?;
            (file, site, Some(revision))
        }
        None => match subject.engine_read(client, None)? {
            Hosted::Inspected { file, site } => (file, site, None),
            answer => return Err(other(answer)),
        },
    };
    let sources = match (selected, revision) {
        (Some(sources), _) => sources,
        (_, Some(revision)) => selection::snapshot(&r.cwd, &file, &revision)?,
        _ => crate::authored::Sources::read(&r.cwd).map_err(failure)?,
    };
    Ok((file, site, sources))
}

fn place(path: &str, range: [u32; 2], position: [u32; 4]) -> Value {
    json!({"file":path,"start":range[0],"end":range[1],"line":position[0],
        "col":position[1],"end_line":position[2],"end_col":position[3]})
}

/// A source position answers every smallest compiler node at that extent. A test id
/// follows the existing Inspect record in the other direction, without another host op.
pub fn provenance(request: &Request) -> Outcome {
    run(request, |r, client| {
        let subject = selection::subject(r, client)?;
        let mut parts = subject.address.rsplitn(3, ':');
        let parsed = (|| {
            Some((
                parts.next()?.parse::<u32>().ok()?,
                parts.next()?.parse::<u32>().ok()?,
                parts.next()?,
            ))
        })();
        let nodes =
            match parsed {
                Some((col, line, file)) => {
                    let table = development(r, None, None)?;
                    table.nodes_at(file, line, col).into_iter().map(|(id, at)| {
                    json!({"node":id,"place":place(&at.path,at.range,at.position)})
                }).collect::<Vec<_>>()
                }
                None => {
                    let (file, site, sources) = site(r, client, &subject)?;
                    let mounted = mounted_declaration(r, &file, &site, &sources)?;
                    vec![json!({"node":mounted.id,"place":mounted.place})]
                }
            };
        if nodes.is_empty() {
            return Err(explained(ids::SESSION_NO_TARGET,
                format!("`{}` produced no node; choose a declaration's source position or a rendered test id", subject.label)));
        }
        let text = serde_json::to_string_pretty(&nodes).expect("nodes serialize");
        Ok(Outcome::new(
            json!({"checkpoint":client.checkpoint(),"subject":subject.label,"nodes":nodes}),
            text,
        ))
    })
}

fn development(
    r: &Request,
    sources: Option<&crate::authored::Sources>,
    session: Option<&mut contract::CompileSession>,
) -> Result<contract::DevelopmentTable, Diagnostic> {
    let (plan, map) = mapped(r, sources, session)?;
    let bytes = plan.encode();
    let table = map.development_table(&bytes, &r.cwd).map_err(failure)?;
    contract::SourceMap::read_development_table(&table, &bytes).map_err(failure)
}

fn mapped(
    r: &Request,
    sources: Option<&crate::authored::Sources>,
    session: Option<&mut contract::CompileSession>,
) -> Result<(exact_plan::Plan, contract::SourceMap), Diagnostic> {
    let entry = sources
        .map_or(r.cwd.as_path(), |sources| sources.root())
        .join("app.contract");
    let mut own;
    let session = match session {
        Some(session) => session,
        None => {
            own = contract::CompileSession::new();
            &mut own
        }
    };
    if r.host.and_then(|host| host.split('#').next()) == Some("web") {
        session
            .compile_path_mapped_with_omissions(&entry, true)
            .map_err(|errors| {
                errors
                    .into_iter()
                    .next()
                    .expect("compiler refused with a diagnostic")
            })
    } else {
        session.compile_path_mapped(&entry)
    }
    .map_err(|error| {
        failure(match sources {
            Some(sources) => sources.public_error(error),
            None => error.to_string(),
        })
    })
}

/// Parse an authored position, leaving omitted columns for the carrier's source.
fn position(place: &str) -> Option<SourcePosition> {
    let (prefix, last) = place.rsplit_once(':')?;
    let last = last.parse().ok()?;
    let explicit = prefix
        .rsplit_once(':')
        .and_then(|(file, line)| Some((file, line.parse().ok()?)));
    let (file, line, col) = explicit.map_or((prefix, last, None), |(file, line)| {
        (file, line, Some(last))
    });
    (!file.is_empty()).then(|| SourcePosition {
        file: file.into(),
        line,
        col,
    })
}

fn web_lookup(
    r: &Request,
    client: &Client,
    mut at: SourcePosition,
) -> Result<Option<Located>, Diagnostic> {
    let revision = || crate::authored::Sources::read(&r.cwd).map_err(failure);
    let local = (|| {
        let sources = revision()?;
        let col = at
            .resolve_column(|file| sources.text(file))
            .ok_or_else(|| {
                explained(
                    ids::SESSION_NO_TARGET,
                    "give a position in the page's authored source",
                )
            })?;
        let mut session = contract::CompileSession::new();
        for (_, path, text) in sources.contracts() {
            if let Some(text) = text {
                session.set_contract_overlay(path.to_owned(), text);
            }
        }
        if let Some((path, text)) = sources.app_design().map_err(failure)? {
            session.set_design_overlay(Some((path.to_owned(), text.into())));
        }
        let table = development(r, Some(&sources), Some(&mut session))?;
        if sources.revision() != revision()?.revision() {
            return Err(failure(
                "the app's source changed during lookup; reopen the page and retry",
            ));
        }
        Ok((col, table, sources))
    })();
    let (col, table, sources) = local.or_else(|refused| {
        on(client, "web", Record::Revisions)?;
        Err(refused)
    })?;
    let declared = table.nodes_at(&at.file, at.line, col);
    let sites: Vec<_> = declared.iter().map(|(site, _)| *site).collect();
    let mounted = Record::MountedAt {
        place: at,
        sites: sites.clone(),
        source_revision: sources.revision().into(),
    };
    match on(client, "web", mounted)? {
        Hosted::Located(located) => Ok(located),
        Hosted::Mounted(nodes) => Ok(declared.first().map(|(_, at)| Located {
            file: at.path.clone(),
            range: at.range,
            position: at.position,
            sites,
            nodes,
        })),
        other => Err(super::other(other)),
    }
}

/// Every mounted node made by the smallest declaration containing a source place
/// (LLP 1172.025 A4). A declaration can have no mounted nodes.
pub fn lookup(request: &Request) -> Outcome {
    run(request, |r, client| {
        let subject = target(r);
        let no = |why: String| explained(ids::SESSION_NO_TARGET, why);
        let Some(mut at) = position(subject) else {
            if let Some(host) = r.host {
                on(client, host, Record::Revisions)?;
            }
            return Err(no(format!(
                "`{subject}` is no source place; give file:line:col or file:line"
            )));
        };
        let absent = || {
            no(format!(
                "`{subject}` is no declaration that makes a node; choose a place inside a view's element"
            ))
        };
        let located = match r.host {
            Some("web") => web_lookup(r, client, at)?,
            Some(host) => {
                let source_revision = if ios(Some(host)) && at.col.is_none() {
                    let local = (|| {
                        let sources = crate::authored::Sources::read(&r.cwd).map_err(failure)?;
                        // A line the local source lacks is still sent with its revision: the
                        // carrier refuses a stale source before it says nothing is there.
                        at.resolve_column(|file| sources.text(file));
                        sources.publication_contract_revision().map_err(failure)
                    })();
                    local.or_else(|refused| {
                        on(client, host, Record::Revisions)?;
                        Err(refused)
                    })?
                } else {
                    String::new()
                };
                let mounted = Record::MountedAt {
                    place: at,
                    sites: Vec::new(),
                    source_revision,
                };
                match on(client, host, mounted)? {
                    Hosted::Located(located) => located,
                    other => return Err(super::other(other)),
                }
            }
            None => ask(client, Op::MountedAt(at), pick!(Answer::Located, m => m))?,
        };
        let Located {
            file,
            range,
            position,
            sites,
            nodes,
        } = located.ok_or_else(absent)?;
        let declaration = place(&file, range, position);
        let [line, col, end_line, end_col] = position;
        let mut text = format!("{file}:{line}:{col}-{end_line}:{end_col}");
        if nodes.is_empty() {
            text += " is a declaration with no node mounted now\n";
        }
        for n in &nodes {
            let id = n
                .test_id
                .as_deref()
                .map_or("absent".into(), |t| format!("{t:?}"));
            let keys = n
                .keys
                .as_ref()
                .map_or("absent".into(), |k| format!("[{}]", k.join(", ")));
            let node = n.node.map_or("absent".into(), |n| n.to_string());
            text += &format!("\nnode {node} site {} keys {keys} test id {id}", n.site);
        }
        let result = json!({"checkpoint": client.checkpoint(), "subject": subject,
            "declaration": declaration, "sites": sites, "nodes": nodes});
        Ok(Outcome::new(result, text.trim_end().to_string() + "\n"))
    })
}

#[derive(Debug)]
pub(super) struct Inspection {
    pub place: Value,
    pub component: String,
    pub chain: Vec<Value>,
    pub styles: Vec<Value>,
    pub instance: Option<Value>,
}

struct MountedDeclaration {
    id: usize,
    place: Value,
    instance: Option<Value>,
    map: contract::SourceMap,
    plan_bytes: Vec<u8>,
}

fn mounted_declaration(
    r: &Request,
    file: &str,
    site: &Site,
    sources: &crate::authored::Sources,
) -> Result<MountedDeclaration, Diagnostic> {
    let verify = ios(r.host) && site.instance.is_some();
    let changed = || {
        failure(format!(
            "{file}: the source differs from the mounted publication; reopen the app"
        ))
    };
    if verify {
        let local = sources.publication_contract_revision().map_err(failure)?;
        if site.contract_revision.as_deref() != Some(&local) {
            return Err(changed());
        }
    }
    let (plan, map) = mapped(r, Some(sources), None)?;
    let bytes = plan.encode();
    let table = map.development_table(&bytes, &r.cwd).map_err(failure)?;
    let table = contract::SourceMap::read_development_table(&table, &bytes).map_err(failure)?;
    // A same-length source edit keeps every extent: only the digest tells the two apart.
    if (verify || site.contract_revision.is_some())
        && table.contract_revision() != site.contract_revision.as_deref()
    {
        return Err(changed());
    }
    let caller = site
        .instance
        .as_ref()
        .map(|instance| {
            let id = exact_plan::ComponentUsesId(instance.use_id);
            let at = table
                .component_use(id)
                .filter(|at| {
                    let file = instance.file.as_deref();
                    at.range == [instance.source.start, instance.source.end]
                        && if verify {
                            file == Some(&at.path)
                        } else {
                            file.is_none_or(|file| file == at.path)
                        }
                })
                .ok_or_else(|| {
                    failure(
                        "the component use differs from the inspected publication; reopen the app",
                    )
                })?;
            let def = plan
                .component_uses
                .get(id.0 as usize)
                .ok_or_else(changed)?
                .def;
            Ok::<_, Diagnostic>((def, place(&at.path, at.range, at.position)))
        })
        .transpose()?;
    let definition = caller.as_ref().map(|(def, _)| *def);
    let matches = |id: u64, at: &contract::DevelopmentLocation| {
        at.path == file
            && at.range == [site.source.start, site.source.end]
            && definition.is_none_or(|def| map.node_component(id as usize) == Some(def))
    };
    let (id, at) = if let Some(id) = site.declaration.map(u64::from) {
        let at = table
            .get(0, id)
            .filter(|at| matches(id, at))
            .ok_or_else(changed)?;
        (id, at)
    } else {
        let mut candidates = table.node_locations().filter(|&(id, at)| matches(id, at));
        let found = candidates.next().ok_or_else(changed)?;
        if candidates.next().is_some() {
            return Err(failure(
                "multiple plan nodes share this declaration; rebuild the development host",
            ));
        }
        found
    };
    Ok(MountedDeclaration {
        id: id as usize,
        place: place(file, at.range, at.position),
        instance: caller.map(|(_, at)| at),
        map,
        plan_bytes: bytes,
    })
}

pub(super) fn inspection(
    r: &Request,
    client: &Client,
    file: &str,
    site: &Site,
    subject: &selection::Subject,
    sources: &crate::authored::Sources,
) -> Result<Inspection, Diagnostic> {
    let mounted = mounted_declaration(r, file, site, sources)?;
    let rows: Value = serde_json::from_str(&mounted.map.json(&mounted.plan_bytes))
        .map_err(|e| internal(&e.to_string()))?;
    let node = &rows["nodes"][mounted.id];
    let mut chain = node["chain"]
        .as_array()
        .expect("map node has a call chain")
        .clone();
    for call in &mut chain {
        let path = call["file"].as_str().expect("map call has a source file");
        call["file"] = json!(sources
            .name_at(Path::new(path))
            .ok_or_else(|| failure("the component call has no public source name"))?);
    }
    let params = contract::forma_params::params_of(&r.cwd.join("app.contract"));
    let text = std::fs::read_to_string(r.cwd.join("app.forma")).ok();
    let designs = contract::forma_levels::Designs::read(
        "app.forma",
        text.as_deref(),
        &params,
        &contract_lower::forma_vocab(),
    );
    let mut styles = vec![];
    for binding in node["bindings"].as_array().into_iter().flatten() {
        let property = binding["row"].as_str().unwrap_or_default();
        // These are the style observations the host contract currently reads.
        if !["text_color", "row_gap"].contains(&property) {
            continue;
        }
        let test_id = subject.address.clone();
        let value = if r.target.is_none() {
            style_reader::read_trace(r.host, client, subject, property)?
                .into_iter()
                .next()
                .map(|row| row.value)
        } else {
            match r.host {
                Some(host) => match on(
                    client,
                    host,
                    Record::Style {
                        test_id,
                        property: property.into(),
                    },
                )? {
                    Hosted::Style(value) => Ok(value),
                    answer => return Err(other(answer)),
                },
                None => ask(
                    client,
                    Op::Style {
                        test_id,
                        property: property.into(),
                    },
                    pick!(Answer::Style,v=>v),
                )?,
            }
            .map_err(failure)?
        };
        let origin = match site.tokens.iter().find(|(p, _)| p == property) {
            Some((_, name)) => {
                let token = designs
                    .app
                    .as_ref()
                    .and_then(|d| d.tokens.iter().find(|t| t.name.value == *name))
                    .ok_or_else(|| {
                        failure(format!(
                            "token `{name}` has no app design place; inspect its package design"
                        ))
                    })?;
                json!({"kind":"token","name":name,"place":{"file":"app.forma","line":token.value.line,"col":token.value.col}})
            }
            None => {
                let mut at = binding["at"].clone();
                if let Some(file) = at["file"].as_str() {
                    let public = sources.name_at(Path::new(file)).ok_or_else(|| {
                        failure("the style has no public source name; inspect its package design")
                    })?;
                    at["file"] = json!(public);
                }
                json!({"kind":if binding["origin"] == "own" {"literal"} else {"rule"},"place":at})
            }
        };
        styles.push(json!({"property":property,"value":value,"origin":origin}));
    }
    Ok(Inspection {
        place: mounted.place,
        component: node["component"]
            .as_str()
            .expect("map node has a component")
            .into(),
        chain,
        styles,
        instance: mounted.instance,
    })
}
