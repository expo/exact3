use super::*;
use exact_session_host_engine::Interim;

fn source_app() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes")
}
pub(super) fn loaded(host: &mut dyn Host) {
    assert!(host.send(Record::Open("/".into())).result.is_ok());
    let Answered::Requests(work) = host.send(Record::Requests).result.unwrap() else {
        panic!("requests")
    };
    assert!(host
        .send(Record::Reply {
            capability: work[0].capability.clone(),
            reply: Completion::Response {
                status: 200,
                headers: vec![],
                body:
                    br#"[{"id":1,"title":"One"},{"id":2,"title":"Two"},{"id":3,"title":"Three"}]"#
                        .to_vec()
            },
        })
        .result
        .is_ok());
}
fn inspect(host: &mut dyn Host, id: &str) -> Value {
    let Answered::Inspected {
        file,
        site:
            exact_session_host::Site {
                source,
                tokens,
                contract_revision: None,
                instance: None,
                ..
            },
    } = host.send(Record::Inspect(id.into())).result.unwrap()
    else {
        panic!("inspection")
    };
    // The interface carries source and tokens, with no list-key field.
    json!({"file":file,"site":{"source":source,"tokens":tokens}})
}
fn agrees(actual: &Value, expected: &Value) -> bool {
    actual["file"] == expected["file"]
        && actual["site"]["source"]["start"] == expected["site"]["source"]["start"]
        && actual["site"]["source"]["end"] == expected["site"]["source"]["end"]
        && actual["site"]["tokens"] == expected["site"]["tokens"]
}

struct EngineInspection<'a>(&'a mut Web, &'a mut Interim);
impl Host for EngineInspection<'_> {
    fn about(&self) -> &About {
        self.0.about()
    }
    fn send(&mut self, record: Record) -> Answer {
        if matches!(record, Record::Inspect(_)) {
            self.1.send(record)
        } else {
            self.0.send(record)
        }
    }
}

/// The oracle is the engine's answer; after a page-only edit, that answer plus the edit.
/// A second engine cannot see that edit, so substituting it is refused by this path.
#[test]
fn inspection_acceptance_follows_the_page_and_refuses_an_engine_lookup() {
    let mut running = Running::launch("");
    let mut engine =
        Interim::launch(&source_app(), &running.scratch.path().join("reference")).unwrap();
    loaded(&mut running.host);
    loaded(&mut engine);
    for id in ["row-1", "row-2", "row-3", "title-3"] {
        assert!(
            agrees(&inspect(&mut running.host, id), &inspect(&mut engine, id)),
            "{id}"
        );
    }
    let keys = running
        .probe("['row-1','row-2','row-3'].map(id=>document.body.sessionHost.node(id).dataset.k)");
    assert_eq!(
        keys.as_array()
            .unwrap()
            .iter()
            .map(Value::to_string)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    let mut expected = inspect(&mut engine, "title-3");
    let changed = expected["site"]["source"]["start"].as_u64().unwrap() + 1;
    expected["site"]["source"]["start"] = json!(changed);
    running.probe("document.body.sessionHost.inspect('title-3').site.source.start+=1");
    assert!(agrees(&inspect(&mut running.host, "title-3"), &expected));
    assert!(!agrees(
        &inspect(
            &mut EngineInspection(&mut running.host, &mut engine),
            "title-3"
        ),
        &expected
    ));
    eprintln!("seed refused: engine lookup ignores the page's changed site");
    // An element, not a test-id-to-template lookup, selects the page's entry.
    let expected = inspect(&mut engine, "row-3");
    running.probe("document.body.sessionHost.node('row-3').dataset.site=document.body.sessionHost.node('title-3').dataset.site");
    assert!(!agrees(&inspect(&mut running.host, "row-3"), &expected));
    eprintln!("seed refused: list row uses another element's site");
    assert!(running
        .host
        .send(Record::Inspect("missing".into()))
        .result
        .is_err());
    assert!(engine.send(Record::Close).result.is_ok());
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        if entry.file_name() == ".exact" {
            continue;
        }
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}
fn table(running: &mut Running) -> Value {
    running.probe("['row-3','title-3'].map(id=>document.body.sessionHost.inspect(id))")
}
fn rewrite(running: &Running, stale: &Value) {
    for name in ["index.html", "routes/1.html", "404.html"] {
        let path = running.host.dir.join("publication").join(name);
        let html = std::fs::read_to_string(&path).unwrap();
        let seed = format!("for(const [id,entry]of ['row-3','title-3'].map((id,i)=>[id,{}[i]])){{const node=r.sessionHost.node(id);if(node)hostSites[Number(node.dataset.site)]=entry;}}", stale);
        // The seeded entries come from the previous build, installed after every commit.
        let anchor = "hostStamp=stamp;hostAdvance();";
        assert_eq!(html.matches(anchor).count(), 1);
        let seeded = html.replace(anchor, &format!("hostStamp=stamp;{seed}hostAdvance();"));
        std::fs::write(path, seeded).unwrap();
    }
}
#[test]
fn inspection_acceptance_rebuilds_sites_and_refuses_the_previous_plan_table() {
    let scratch = tempfile::tempdir().unwrap();
    let app = scratch.path().join("app");
    copy(&source_app(), &app);
    let stale = {
        let mut old = Running::app("", &app);
        loaded(&mut old.host);
        table(&mut old)
    };
    let source = app.join("app.contract");
    std::fs::write(
        &source,
        format!("\n\n{}", std::fs::read_to_string(&source).unwrap()),
    )
    .unwrap();
    let mut fresh = Running::app("", &app);
    let mut engine = Interim::launch(&app, &fresh.scratch.path().join("reference")).unwrap();
    loaded(&mut fresh.host);
    loaded(&mut engine);
    for (i, id) in ["row-3", "title-3"].into_iter().enumerate() {
        let expected = inspect(&mut engine, id);
        assert!(agrees(&inspect(&mut fresh.host, id), &expected));
        assert!(!agrees(&stale[i], &expected));
    }
    let mut seeded = Running::app("", &app);
    rewrite(&seeded, &stale);
    loaded(&mut seeded.host);
    for id in ["row-3", "title-3"] {
        assert!(!agrees(
            &inspect(&mut seeded.host, id),
            &inspect(&mut engine, id)
        ));
    }
    eprintln!("seed refused: previous plan's sites after a source rebuild");
    assert!(engine.send(Record::Close).result.is_ok());
}

#[test]
fn inspection_development_bytes_and_printed_positions() {
    let scratch = tempfile::tempdir().unwrap();
    let out = scratch.path().join("publication");
    let result = exact_static_web::build(&exact_static_web::Build {
        app: source_app(),
        out: out.clone(),
        development: true,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let source = std::fs::read_to_string(source_app().join("app.contract")).unwrap();
    let mut total = 0;
    for name in ["index.html", "routes/1.html", "404.html"] {
        let html = std::fs::read_to_string(out.join(name)).unwrap();
        let start = html.find("let hostSites=").unwrap();
        let value = start + "let hostSites=".len();
        let mut reader = serde_json::Deserializer::from_str(&html[value..]).into_iter::<Value>();
        let sites = reader.next().unwrap().unwrap();
        let end = value + reader.byte_offset();
        for site in sites.as_array().unwrap() {
            let offset = site["site"]["source"]["start"].as_u64().unwrap() as usize;
            let prefix = &source[..offset];
            assert_eq!(
                site["position"][0],
                prefix.bytes().filter(|b| *b == b'\n').count() + 1
            );
            assert_eq!(
                site["position"][1],
                prefix.rsplit('\n').next().unwrap().len() + 1
            );
        }
        // Count precisely the new table, element attributes and lookup in this publication.
        let mut before = format!("{}{}", &html[..start], &html[end..]);
        let method = before.find("  inspect(id){").unwrap();
        let next = before[method..].find("  open:hostOpen,").unwrap() + method;
        before.replace_range(method..next, "");
        for id in (0..sites.as_array().unwrap().len()).rev() {
            before = before.replace(&format!(",'data-site':{id}"), "");
        }
        let added = html.len() - before.len();
        total += added;
        eprintln!(
            "inspection development bytes: {name}: +{added} raw ({} total)",
            html.len()
        );
    }
    eprintln!("inspection development bytes: notes total: +{total} raw");
}

#[test]
fn mounted_keys_follow_emitted_frames_and_refuse_missing_or_reversed_keys() {
    let mut running = Running::launch("");
    let mut reference =
        Interim::launch(&source_app(), &running.scratch.path().join("reference")).unwrap();
    loaded(&mut running.host);
    loaded(&mut reference);
    let site = running
        .probe("+document.body.sessionHost.node('title-1').dataset.site")
        .as_u64()
        .unwrap();
    let read = |host: &mut dyn Host| {
        let Answered::Mounted(rows) = host.send(Record::Mounted(vec![site])).result.unwrap() else {
            panic!("mounted rows")
        };
        rows.into_iter()
            .map(|row| (row.test_id, row.keys.unwrap_or_default()))
            .collect::<Vec<_>>()
    };
    let expected = read(&mut reference);
    assert_eq!(expected.len(), 3);
    assert!(expected.iter().all(|(_, keys)| keys.len() == 2));
    assert_eq!(read(&mut running.host), expected);
    let answer = running.host.send(Record::SetToken {
        name: "note.ink".into(),
        value: "#B91C1C".into(),
        range: None,
    });
    assert!(answer.result.is_ok());
    assert_eq!(read(&mut running.host), expected);
    running.probe("self.savedMounted=document.body.sessionHost.mounted;true");
    for mutation in ["[]", "row.keys.slice().reverse()"] {
        running.probe(&format!("document.body.sessionHost.mounted=sites=>savedMounted(sites).map(row=>({{...row,keys:{mutation}}}));true"));
        assert_ne!(read(&mut running.host), expected, "seed {mutation}");
        eprintln!("mounted keys seed refused: {mutation}");
    }
    running.probe("document.body.sessionHost.mounted=savedMounted;self.savedKey=document.body.sessionHost.node('title-1').dataset.k;true");
    for key in [
        "n3[",
        r#"n3[[1,"no-ordinal"]]"#,
        r#"n3[["u","9"]]"#,
        r#"n3[["u",-1]]"#,
    ] {
        running.probe(&format!(
            "document.body.sessionHost.node('title-1').dataset.k={};true",
            json!(key)
        ));
        let refusal = running
            .host
            .send(Record::Mounted(vec![site]))
            .result
            .unwrap_err();
        assert!(
            refusal
                .message
                .contains("rebuild the development publication"),
            "{refusal:?}"
        );
    }
    running.probe("document.body.sessionHost.node('title-1').dataset.k=savedKey;true");
    assert!(reference.send(Record::Close).result.is_ok());
}

#[test]
fn shared_component_inspection_reads_the_mounted_caller_and_repeat_keys() {
    let app = tempfile::tempdir().unwrap();
    let source = r#"use Card from "./card.contract"
component App:
  view:
    column:
      text "Edit" testId="edit" opacity=1
      Card(label="one")
      Card(label="two")
"#;
    let card = r#"component Card:
  props:
    label: string
  view:
    column:
      for item in ["key:u9"] key=item:
        Head(name=label)

component Head:
  props:
    name: string
  view:
    text name testId=name role="heading" aria-level=2
"#;
    std::fs::write(app.path().join("card.contract"), card).unwrap();
    std::fs::write(app.path().join("app.contract"), source).unwrap();
    std::fs::write(
        app.path().join("app.json"),
        r#"{"name":"Calls","app":{"id":"dev.exact.calls","name":"Calls"}}"#,
    )
    .unwrap();
    let mut running = Running::app("", app.path());
    running.host.send(Record::Open("/".into())).result.unwrap();
    let mut current = source.to_string();
    for id in ["one", "two"] {
        let Answered::Inspected { site, file } = running
            .host
            .send(Record::Inspect(id.into()))
            .result
            .unwrap()
        else {
            panic!("inspected node")
        };
        let instance = site.instance.expect("the mounted Card caller");
        assert_eq!(instance.file.as_deref(), Some("app.contract"));
        assert_eq!(file, "card.contract");
        let call = &current[instance.source.start as usize..instance.source.end as usize];
        assert_eq!(call, format!("Card(label=\"{id}\")"));
        let Answered::Mounted(nodes) = running
            .host
            .send(Record::Mounted(vec![u64::from(site.declaration.unwrap())]))
            .result
            .unwrap()
        else {
            panic!("mounted nodes")
        };
        assert_eq!(nodes.len(), 2);
        let row = nodes
            .iter()
            .find(|n| n.test_id.as_deref() == Some(id))
            .unwrap();
        assert_eq!(row.use_id, Some(instance.use_id));
        assert_eq!(row.keys.as_deref().unwrap(), [r#""key:u9""#]);
        let target = exact_session_host::selection::Target::TestId(id.into());
        let selected = running
            .host
            .send(Record::SelectNode(SelectionCandidate::Target(target)))
            .result
            .unwrap();
        let Answered::SelectionRead(Ok(found)) = selected else {
            panic!("selection: {selected:?}")
        };
        let held = found.identity.unwrap();
        assert_eq!(held.use_id, row.use_id);
        if id == "one" {
            running
                .host
                .send(Record::SetStyle {
                    test_id: "edit".into(),
                    property: "opacity".into(),
                    value: "0.625".into(),
                })
                .result
                .unwrap();
            current = running
                .host
                .sources
                .text("app.contract")
                .unwrap()
                .to_owned();
            assert_ne!(current, source);
        }
        let again = running
            .host
            .send(Record::SelectNode(SelectionCandidate::Site(held)))
            .result
            .unwrap();
        let Answered::SelectionRead(Ok(found)) = again else {
            panic!("held selection: {again:?}")
        };
        assert_eq!(found.node.test_id.as_deref(), Some(id));
        let call = found.site.instance.unwrap().source;
        assert_eq!(
            &current[call.start as usize..call.end as usize],
            format!("Card(label=\"{id}\")")
        );
    }
}

#[test]
fn mounted_frame_work_is_bounded_and_refuses_excess_reads() {
    let method = include_str!("../../../../web/src/host-dev-mount.js");
    // For one selected site, N mounted elements and D lexical frames per element,
    // one native query enumerates N elements; the decoder then reads at most
    // N + M*(3 + 8D) node fields/frame entries (M selected).
    for (seed, expected) in [("", 0), ("excess", 2), ("missing", 3)] {
        let script = format!(
            r#"
let reads=0,queries=0;
const parse=JSON.parse;
JSON.parse=text=>{{const frames=parse(text);return new Proxy(frames,{{get(a,k){{if(/^\d+$/.test(String(k))){{reads++;return new Proxy(a[k],{{get(f,j){{if(/^\d+$/.test(String(j)))reads++;return f[j];}}}});}}return a[k];}}}});}};
const r={{querySelectorAll:()=>{{queries++;return nodes;}}}},check={{mounted:(sites,elements=[...r.querySelectorAll('[data-site]')])=>elements.{method}}};
let nodes=[];
for(const n of [8,64]){{
 nodes=Array.from({{length:n}},(_,id)=>({{parentElement:r,dataset:new Proxy({{site:'3',testid:'row-'+id,k:'n3'+JSON.stringify([[4,'"outer:[]":0'],[5,id+':2']])}},{{get(a,k){{reads++;return a[k];}}}})}}));
 reads=0;queries=0;const start=performance.now();if({seed:?}==='excess')check.mounted([3]);
 const actual=check.mounted([3]);if({seed:?}==='missing')actual.forEach(row=>row.keys=[]);
 if(actual.length!==n||actual.some((row,id)=>JSON.stringify(row.keys)!==JSON.stringify(['"outer:[]"',String(id)])))process.exit(3);
 if(queries>1||reads>n+n*(3+8*2))process.exit(2);
 console.log(JSON.stringify({{n,queries,reads,bound:n+n*(3+8*2),ms:performance.now()-start}}));
}}
"#
        );
        let output = Command::new("bun").args(["-e", &script]).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{seed}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        eprintln!(
            "mounted frame law {seed:?}: {} {}",
            output.status,
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
