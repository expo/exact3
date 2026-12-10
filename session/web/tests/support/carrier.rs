use super::*;
use exact_session_host::{Completion, Through};
use serde_json::{json, Value};
use std::net::{TcpListener, TcpStream};

#[path = "replies.rs"]
mod replies;

struct Running {
    host: Web,
    resources: Value,
    scratch: tempfile::TempDir,
}
impl Running {
    fn launch(seed: &str) -> Self {
        Self::app(
            seed,
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes"),
        )
    }
    fn app(seed: &str, app: &Path) -> Self {
        let scratch = tempfile::Builder::new()
            .prefix("exws-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut source = include_str!("../../helper.mjs").to_string();
        let transport = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/browser/launch.mjs")
            .canonicalize()
            .unwrap();
        source = source.replace(
            "'../../tools/browser/launch.mjs'",
            &json!(transport).to_string(),
        );
        // Observations belong to the acceptance harness, never to the published carrier.
        source = source.replace("  if(op==='open'){", r#"  if(op==='probe')return evaluate(value);
  if(op==='finish'){
    await quitBrowser(browser,cdp,exited,{kill:()=>browser.kill('SIGKILL')});
    if(server.listening){server.closeAllConnections();await new Promise(resolve=>server.close(resolve));}
    closing=true;return 'closed';
  }
  if(op==='open'){"#);
        source = source.replace("  await call('Page.enable');", r#"  await call('Page.enable');
  await call('Page.addScriptToEvaluateOnNewDocument',{source:`self.witness=0;self.hostErrors=[];addEventListener('error',e=>self.hostErrors.push(e.message));
    for(const kind of ['click','input'])addEventListener(kind,e=>{
      if(e.isTrusted&&(kind!=='click'||e.target.closest('button')))self.witness++;
    },true);
    navigation.addEventListener('navigate',e=>{if(e.isTrusted&&e.navigationType==='traverse'&&e.destination.index<navigation.currentEntry.index)self.witness++;});`});"#);
        let reply =
            "      emit({at,result:{Ok:result},offer:awaitingEdit?.id,offer_url,...receipt});";
        assert_eq!(source.matches(reply).count(), 1);
        source = source.replace(reply, &format!(r#"      writeFileSync(join(dir,'witness.json'),JSON.stringify(booted&&!closing?await evaluate('self.witness'):0));
{reply}"#));
        std::fs::write(scratch.path().join("witness.json"), "0").unwrap();
        match seed {
            "direct-input" | "false-platform" => source = source.replace(
                "for(const type of ['mousePressed','mouseReleased'])await call('Input.dispatchMouseEvent',{type,...box,button:'left',clickCount:1});",
                "await evaluate(`${surface}.node(${JSON.stringify(id)}).click()`);",
            ),
            "kept-storage" => {
                source = source.replace("if(context)await cdp.send('Target.disposeBrowserContext',{browserContextId:context});", "");
                source = source.replace("({browserContextId:context}=await cdp.send('Target.createBrowserContext'));", "if(!context)({browserContextId:context}=await cdp.send('Target.createBrowserContext'));");
            }
            "live-browser" => {
                source = source.replace("if(browser)await quitBrowser(browser,cdp,exited,{kill:()=>browser.kill('SIGKILL')});", "");
                source = source.replace("if(closing)break;", "if(closing&&JSON.parse(line)==='close'){closing=false;continue;}if(closing)break;");
            }
            "stale-revisions" => {
                assert_eq!(source.matches(reply).count(), 1);
                source = source.replace(reply, &format!("      if(record==='revisions')at={{applied:0,presented:0}};
{reply}"));
            }
            "edit-drift" => source = source.replace("return {token_set:'kept'};", "await evaluate(`${surface}.node('title-1').style.color='#000000'`);return {token_set:'kept'};"),
            "reload-kept" | "style-reload" | "style-reload-unchecked" => {
                let anchor = if seed == "reload-kept" { "return {token_set:'kept'};" } else { "return {style_set:'kept'};" };
                assert_eq!(source.matches(anchor).count(), 1);
                source = source.replace(anchor, &format!(r#"await evaluate('self.tookEdit=true');
    await call('Page.reload');
    const ready='!self.tookEdit&&!!document.body?.sessionHost';
    for(let i=0;i<500&&!await evaluate(ready);i++)await new Promise(resolve=>setTimeout(resolve,10));
    if(!await evaluate(ready))throw Error('The write did not reach the retiring document');
    {anchor}"#));
                if seed.ends_with("unchecked") {
                    let guard = "if(self.exactSessionDocument!==${JSON.stringify(documentId)}||!host)return null;";
                    assert_eq!(source.matches(guard).count(), 1);
                    source = source.replace(guard, "if(!host)return null;");
                }
            }
            "style-drift" => source = source.replace("return {style_set:'kept'};", "await evaluate(`${surface}.node('not-found').style.rowGap='4px'`);return {style_set:'kept'};"),
            "edit-after-reload" | "edit-after-reload-unchecked" => {
                let anchor = "  if(op==='close'){await stop();return 'closed';}";
                assert_eq!(source.matches(anchor).count(), 1);
                source = source.replace(anchor, &format!(r#"  if((op==='set_token'||op==='set_style')&&!act.reloaded){{
    act.reloaded=true;
    await evaluate('self.beforeEditReload=true');
    await call('Page.reload');
    const ready='!self.beforeEditReload&&!!document.body?.sessionHost';
    for(let i=0;i<500&&!await evaluate(ready);i++)await new Promise(resolve=>setTimeout(resolve,10));
    if(!await evaluate(ready))throw Error('The reload did not install a replacement document');
  }}
{anchor}"#));
                if seed.ends_with("unchecked") {
                    let guard = "if(self.exactSessionDocument!==${JSON.stringify(documentId)}||!host)return false;";
                    assert_eq!(source.matches(guard).count(), 1);
                    source = source.replace(guard, "if(!host)return false;");
                }
            }
            "delayed-body" | "delayed-body-unsafe" => source = source.replace(
                "else res.end(readFileSync(join(site,row?.document??'404.html')));",
                "else {res.write('<!doctype html><html><head><title>Loading</title>');setTimeout(()=>res.end('</head>'+readFileSync(join(site,row?.document??'404.html'))),150);}",
            ),
            "hidden-input" => {
                let anchor = "!node.checkVisibility({checkOpacity:true,checkVisibilityCSS:true})";
                assert_eq!(source.matches(anchor).count(), 1);
                source = source.replace(anchor, "false");
            }
            "lookup-history" | "lookup-history-unchecked" => {
                let anchor = "      await call('Page.navigate',{url:destination});";
                assert_eq!(source.matches(anchor).count(), 1);
                source = source.replacen(anchor, &format!(r#"
      await call('Page.navigate',{{url:destination+'?launch=1'}});
      await settleTraversal(destination+'?launch=1');
{anchor}"#), 1);
                if seed == "lookup-history-unchecked" {
                    let guard = "if(revision!==source_revision)throw Error('The publication source changed; reopen the page before lookup');";
                    assert_eq!(source.matches(guard).count(), 1);
                    source = source.replacen(guard, "", 1);
                }
            }
            "missing-surface" | "accept-elsewhere" | "first-row-only" | "stale-texts" | "table-style" | "" => {}
            _ => panic!("unknown seed"),
        }
        if seed == "false-platform" {
            source = source.replace("if(op!=='back'&&(!frame.input?.[kind]?.trusted||frame.input[kind].serial<=before))", "if(false)");
        }
        if seed == "delayed-body-unsafe" {
            let anchor = "&&!!document.body?.sessionHost";
            assert_eq!(source.matches(anchor).count(), 1);
            source = source.replace(anchor, "&&!!${surface}");
        }
        let helper = scratch.path().join("helper.mjs");
        std::fs::write(&helper, source).unwrap();
        let host = Web::start(app, scratch.path(), "notes", &helper).unwrap();
        if seed == "stale-texts" {
            let publication = host.dir.join("publication");
            for name in ["index.html", "routes/1.html", "404.html"] {
                let path = publication.join(name);
                let html = std::fs::read_to_string(&path).unwrap();
                let seeded = html.replace("texts:id=>hostTexts(hostFind(hostReadRows(),id)),", "texts:id=>{const value=hostTexts(hostFind(hostReadRows(),id)),old=hostReads.get(id);hostReads.set(id,value);return old||value;},");
                let seeded = seeded.replace(
                    "r.sessionHost={",
                    "const hostReads=new Map();r.sessionHost={",
                );
                assert_ne!(seeded, html);
                std::fs::write(path, seeded).unwrap();
            }
        }
        if seed == "table-style" {
            for name in ["index.html", "routes/1.html", "404.html"] {
                let path = host.dir.join("publication").join(name);
                let html = std::fs::read_to_string(&path).unwrap();
                let seeded = html.replace("const value=getComputedStyle(node).getPropertyValue(css);", "const copy=node.cloneNode(false);copy.style.cssText=hostStyles[node.dataset.site];r.append(copy);const value=getComputedStyle(copy).getPropertyValue(css);copy.remove();");
                assert_ne!(seeded, html);
                std::fs::write(path, seeded).unwrap();
            }
        }
        if ["missing-surface", "accept-elsewhere", "first-row-only"].contains(&seed) {
            let path = host.dir.join("publication/index.html");
            let html = std::fs::read_to_string(&path).unwrap();
            let (from, to) = match seed {
                "missing-surface" => ("r.sessionHost=", "r.missingSurface="),
                "accept-elsewhere" => ("if(raw!=='/')", "if(false)"),
                _ => (
                    "node.setAttribute('style',value+node._hostStyleSuffix);",
                    "if(node.dataset.testid!=='row-2')node.setAttribute('style',value+node._hostStyleSuffix);",
                ),
            };
            assert_eq!(html.matches(from).count(), 1);
            std::fs::write(path, html.replace(from, to)).unwrap();
        }
        let resources =
            serde_json::from_slice(&std::fs::read(host.dir.join("resources.json")).unwrap())
                .unwrap();
        Self {
            host,
            resources,
            scratch,
        }
    }
    fn probe(&mut self, expression: &str) -> Value {
        self.raw(json!({"probe": expression}))["result"]["Ok"].clone()
    }
    fn raw(&mut self, value: Value) -> Value {
        writeln!(self.host.input, "{value}").unwrap();
        self.host.input.flush().unwrap();
        self.host.read().unwrap()
    }
    /// The same prefix checks the control and each mutation, plus facts Host cannot expose.
    fn acceptance(&mut self) -> Vec<&'static str> {
        let mut failures = vec![];
        let opened = self.host.send(Record::Open("/".into()));
        assert!(opened.result.is_ok(), "{opened:?}");
        let _ = self.host.send(Record::Texts("list".into()));
        let work = match self.host.send(Record::Requests).result.unwrap() {
            Answered::Requests(work) => work,
            other => panic!("{other:?}"),
        };
        let exact_session_host::Work {
            capability,
            target,
            method,
            url,
            headers,
            body,
            forced,
            cacheable: _,
        } = &work[0];
        let exact_session_host::CapabilityInfo {
            ticket,
            session,
            generation,
            owner,
            kind,
        } = capability;
        assert!(*ticket > 0 && *session > 0 && *generation > 0);
        assert_eq!(*owner, 0);
        assert_eq!(format!("{kind:?}"), "OneShot");
        assert_eq!(target, "list");
        assert_eq!(method, "GET");
        assert_eq!(url, "https://notes.example/notes");
        assert_eq!(headers, &[("Accept".into(), "application/json".into())]);
        assert!(body.is_empty() && !forced);
        for (field, changed, verdict) in [
            ("ticket", json!(ticket + 100), "UnknownCapability"),
            ("session", json!(session + 1), "WrongSession"),
            ("generation", json!(generation + 1), "StaleGeneration"),
            ("owner", json!(owner + 1), "UnknownCapability"),
            ("kind", json!("Subscription"), "UnknownCapability"),
        ] {
            let mut changed_capability = serde_json::to_value(capability).unwrap();
            changed_capability[field] = changed;
            let capability = serde_json::from_value(changed_capability).unwrap();
            let result = self
                .host
                .send(Record::Reply {
                    capability,
                    reply: Completion::Response {
                        status: 200,
                        headers: vec![],
                        body: vec![],
                    },
                })
                .result
                .unwrap();
            let Answered::Replied(got) = result else {
                panic!("{result:?}");
            };
            assert_eq!(format!("{got:?}"), verdict, "{field}");
        }
        let body = include_bytes!("../../../../apps/notes/data/notes.json").to_vec();
        let result = self.host.send(Record::Reply {
            capability: work[0].capability.clone(),
            reply: Completion::Response {
                status: 200,
                headers: vec![],
                body,
            },
        });
        assert!(matches!(result.result, Ok(Answered::Replied(_))));
        let texts = self.host.send(Record::Texts("list".into()));
        if !matches!(texts.result, Ok(Answered::Texts(ref t)) if t == &["Groceries", "Ideas"]) {
            failures.push("texts at applied");
        }
        let pressed = self.host.send(Record::Press("row-2".into()));
        if !matches!(
            pressed.result,
            Ok(Answered::Input {
                through: Through::Platform,
                ..
            })
        ) {
            failures.push("trusted platform input");
        }
        self.probe("localStorage.setItem('host-check','kept');true");
        assert!(self.host.send(Record::Relaunch).result.is_ok());
        assert!(self.host.send(Record::Open("/".into())).result.is_ok());
        if self.probe("localStorage.getItem('host-check')") != Value::Null {
            failures.push("fresh storage");
        }
        self.probe("document.body.sessionHost.open('/notes/2')");
        let current = self.probe("document.body.sessionHost.frame().at");
        let refusal = self.host.send(Record::Revisions);
        assert!(refusal.result.is_ok());
        if serde_json::to_value(refusal.at).unwrap() != current {
            failures.push("observed revisions");
        }
        let answer = self
            .host
            .exchange(
                &Record::Close,
                Candidate::Replay,
                false,
                &mut JournalDisposition::Keep,
            )
            .unwrap();
        assert!(matches!(answer.result, Ok(Answered::Closed)));
        if alive(self.resources["browser"].as_u64().unwrap()) {
            failures.push("browser ended before close answer");
        }
        let port = self.resources["port"].as_u64().unwrap() as u16;
        if TcpStream::connect(("127.0.0.1", port)).is_ok()
            || TcpListener::bind(("127.0.0.1", port)).is_err()
        {
            failures.push("port released");
        }
        failures
    }
}
fn alive(pid: u64) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}
impl Drop for Running {
    fn drop(&mut self) {
        // Each PID comes from this helper's spawn record; cleanup also covers seeded closes.
        if self.host.child.try_wait().unwrap().is_none() {
            let _ = writeln!(self.host.input, "{{\"finish\":null}}");
            let _ = self.host.input.flush();
            let _ = self.host.read();
        }
        let _ = self.host.child.wait();
        self.host.closed = true;
        let _ = std::fs::remove_dir_all(&self.host.dir);
        assert!(!alive(self.resources["browser"].as_u64().unwrap()));
        assert!(self.scratch.path().exists());
    }
}

#[test]
fn carrier_acceptance_and_each_seed() {
    let control = Running::launch("").acceptance();
    assert!(control.is_empty(), "{control:?}");
    for (seed, refusal) in [
        ("direct-input", "trusted platform input"),
        ("kept-storage", "fresh storage"),
        ("live-browser", "browser ended before close answer"),
        ("stale-texts", "texts at applied"),
        ("stale-revisions", "observed revisions"),
    ] {
        let failures = Running::launch(seed).acceptance();
        assert_eq!(failures, [refusal], "{seed}");
        eprintln!("seed refused: {seed}: {refusal}");
    }
}

#[test]
fn carrier_launches_with_a_competing_loopback_listener() {
    let scratch = tempfile::Builder::new().prefix("exwl-").tempdir().unwrap();
    let web = Path::new(env!("CARGO_MANIFEST_DIR"));
    let competing = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut host = Web::launch(&web.join("../../apps/notes"), scratch.path(), "notes")
        .expect("the carrier binds while another loopback listener is live");
    let resources: Value =
        serde_json::from_slice(&std::fs::read(host.dir.join("resources.json")).unwrap()).unwrap();
    assert_ne!(
        resources["port"].as_u64().unwrap(),
        u64::from(competing.local_addr().unwrap().port())
    );
    let opened = host.send(Record::Open("/".into()));
    assert!(opened.result.is_ok(), "{opened:?}");
    assert!(matches!(
        host.send(Record::Close).result,
        Ok(Answered::Closed)
    ));
}

#[test]
fn sessions_hold_distinct_leases() {
    let scratch = tempfile::Builder::new()
        .prefix("exwl-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
    let mut a = Web::launch(&app, scratch.path(), "a").unwrap();
    let mut b = Web::launch(&app, scratch.path(), "b").unwrap();
    let resources = |id: &str| -> Value {
        serde_json::from_slice(
            &std::fs::read(scratch.path().join(id).join("resources.json")).unwrap(),
        )
        .unwrap()
    };
    assert_ne!(resources("a")["port"], resources("b")["port"]);
    assert_ne!(resources("a")["browser"], resources("b")["browser"]);
    assert!(Web::launch(&app, scratch.path(), "a").is_err());
    assert!(Web::launch(&app, scratch.path(), "../a").is_err());
    assert!(a.send(Record::Close).result.is_ok());
    assert!(b.send(Record::Url).result.is_ok());
    let mut a = Web::launch(&app, scratch.path(), "a").unwrap();
    assert!(a.send(Record::Close).result.is_ok());
    assert!(b.send(Record::Close).result.is_ok());
}

#[test]
fn the_web_host_conforms_with_browser_witness() {
    check_conformance("");
    check_conformance("false-platform");
}
fn check_conformance(seed: &str) {
    let mut running = Running::launch(seed);
    let file = running.host.dir.join("witness.json");
    std::fs::write(&file, "0").unwrap();
    let mut witness = || serde_json::from_slice::<u64>(&std::fs::read(&file).unwrap()).unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
    let start = std::time::Instant::now();
    let report = exact_session_host_conformance::conform_with(
        &mut running.host,
        &app,
        running.scratch.path(),
        Some(&mut witness),
    )
    .unwrap();
    eprintln!("web conformance: {:?}: {report:#?}", start.elapsed());
    if seed.is_empty() {
        assert_eq!(report.failures, []);
    } else {
        assert!(
            report.failures.iter().any(|f| f.what == "witness"),
            "{report:?}"
        );
    }
    assert_eq!(report.unreached, []);
    assert_eq!(report.refused, []);
    assert!(!alive(running.resources["browser"].as_u64().unwrap()));
    assert!(TcpListener::bind((
        "127.0.0.1",
        running.resources["port"].as_u64().unwrap() as u16
    ))
    .is_ok());
}

#[path = "inspection.rs"]
mod inspection;

#[path = "tokens.rs"]
mod tokens;

#[test]
fn scroll_moves_a_real_dom_port_and_clock_is_refused_by_name() {
    use exact_session_host::ScrollMotion;
    let mut run = Running::launch("");
    inspection::loaded(&mut run.host);
    run.probe("(()=>{const n=document.createElement('div');n.dataset.testid='scroll-port';n.style.cssText='height:100px;width:100px;overflow-y:scroll';const content=document.createElement('div');content.style.height='1000px';n.append(content);document.body.append(n);self.scrollEvents=0;n.addEventListener('scroll',()=>self.scrollEvents++);return true;})()");
    for motion in [
        ScrollMotion::End,
        ScrollMotion::End,
        ScrollMotion::By(-20.0),
        ScrollMotion::Start,
    ] {
        let answer = run.host.send(Record::Scroll {
            test_id: "scroll-port".into(),
            motion,
        });
        let Ok(Answered::Scrolled { position, through }) = answer.result else {
            panic!("{answer:?}");
        };
        assert_eq!(through, Through::Platform);
        assert_eq!(position.maximum, 900.0);
        let shown = run.probe("document.querySelector('[data-testid=scroll-port]').scrollTop");
        assert_eq!(shown.as_f64(), Some(position.offset));
        match motion {
            ScrollMotion::End => {
                assert_eq!(position.offset, 900.0);
                assert_eq!(run.probe("self.scrollEvents"), 1);
            }
            ScrollMotion::Start => assert_eq!(position.offset, 0.0),
            _ => assert_eq!(position.offset, 880.0),
        }
    }
    let refusal = run
        .host
        .send(Record::Clock { by_ms: Some(1.0) })
        .result
        .unwrap_err();
    assert_eq!(refusal.id, "cli.host-unsupported");
    assert!(refusal.message.contains("clock"));
    run.host.send(Record::Close).result.unwrap();
}

#[test]
fn reopen_waits_for_a_delayed_body() {
    assert_eq!(
        Running::launch("delayed-body").acceptance(),
        Vec::<&str>::new()
    );
}

#[test]
fn delayed_body_refuses_the_unsafe_poll_seed() {
    let mut run = Running::launch("delayed-body-unsafe");
    let answer = run.host.send(Record::Open("/".into()));
    assert!(answer
        .result
        .unwrap_err()
        .message
        .contains("Cannot read properties of null"));
}

#[path = "unrouted.rs"]
mod unrouted;

#[test]
fn covered_text_reads_follow_current_inputs_and_refuse_a_retained_read() {
    for seed in ["", "covered-read"] {
        let mut running = Running::launch("");
        let mut reference = exact_session_host_engine::Interim::launch(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes"),
            &running.scratch.path().join("reference"),
        )
        .unwrap();
        inspection::loaded(&mut running.host);
        inspection::loaded(&mut reference);
        for record in [
            Record::Press("row-1".into()),
            Record::Type {
                test_id: "title".into(),
                text: "Before refusal".into(),
            },
            Record::Open("/nowhere".into()),
        ] {
            assert!(running.host.send(record.clone()).result.is_ok());
            assert!(reference.send(record).result.is_ok());
        }
        if seed == "covered-read" {
            running.probe("(()=>{const h=document.body.sessionHost;h.texts=id=>{const n=h.node(id);return n?[n.value??n.textContent]:[]};return true;})()");
        }
        let before = running.probe("document.body.sessionHost.frame()");
        let expected = serde_json::to_value(
            reference
                .send(Record::Texts("title".into()))
                .result
                .unwrap(),
        )
        .unwrap();
        let actual = serde_json::to_value(
            running
                .host
                .send(Record::Texts("title".into()))
                .result
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            actual == expected,
            seed.is_empty(),
            "{seed}: {actual} != {expected}"
        );
        assert_eq!(running.probe("document.body.sessionHost.frame()"), before);
        assert!(running.host.send(Record::Back).result.is_ok());
        assert!(reference.send(Record::Back).result.is_ok());
        let expected = serde_json::to_value(
            reference
                .send(Record::Texts("title".into()))
                .result
                .unwrap(),
        )
        .unwrap();
        let actual = serde_json::to_value(
            running
                .host
                .send(Record::Texts("title".into()))
                .result
                .unwrap(),
        )
        .unwrap();
        assert_eq!(actual, expected, "the read preserves the returning draft");
        assert!(reference.send(Record::Close).result.is_ok());
        eprintln!("covered text acceptance {seed:?}: passed");
    }
}

#[test]
fn input_admission_refuses_the_hidden_control_seed() {
    let scratch = tempfile::Builder::new()
        .prefix("exws-input-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Inputs","app":{"id":"com.example.input-admission","name":"Inputs"}}"#,
    )
    .unwrap();
    let source = include_str!("native-input.contract");
    for rows in [8, 64] {
        let mut fixture = source.to_owned();
        for row in 0..rows {
            fixture.push_str(&format!("      text \"row {row}\" testId=\"row-{row}\"\n"));
        }
        std::fs::write(app.join("app.contract"), fixture).unwrap();
        for seed in ["", "hidden-input"] {
            let mut run = Running::app(seed, app);
            assert!(matches!(
                run.host.send(Record::Open("/".into())).result,
                Ok(Answered::Opened(Ok(_)))
            ));
            let mounted=run.probe("(()=>{const host=document.body.sessionHost,lookUp=host.node;self.inputLookups=0;host.node=id=>{self.inputLookups++;return lookUp(id);};return document.querySelectorAll('[data-testid^=row-]').length;})()");
            assert_eq!(mounted, rows);
            let start = std::time::Instant::now();
            let answer = run.host.send(Record::Press("hidden-button".into()));
            let lookups = run.probe("self.inputLookups");
            let events = run.probe("self.witness");
            let texts = run.host.send(Record::Texts("count".into())).result.unwrap();
            let Answered::Texts(texts) = texts else {
                panic!("unexpected text answer: {texts:?}");
            };
            eprintln!(
                "input rows={rows} seed={seed:?} lookups={lookups} trusted_events={events} time={:?}",
                start.elapsed()
            );
            assert_eq!(lookups, 1);
            if seed.is_empty() {
                assert_eq!(answer.result.unwrap_err().id, "session.refused");
                assert_eq!(events, 0);
                assert_eq!(texts, ["Count: 0"]);
            } else {
                assert!(
                    matches!(answer.result, Ok(Answered::Input { .. })),
                    "{answer:?}"
                );
                assert_eq!(events, 1);
                assert_eq!(texts, ["Count: 1"]);
            }
        }
    }
}

#[path = "transactions.rs"]
mod transactions;

#[test]
fn reader_b3_trusted_input_survives_a_stopped_beforeinput() {
    let app = tempfile::tempdir().unwrap();
    std::fs::write(
        app.path().join("app.json"),
        r#"{"name":"Input","app":{"id":"test.input","name":"Input"}}"#,
    )
    .unwrap();
    let source = r#"component App
  state draft = ""
  action edit(text: string)
    draft = text
  view
    column
      input value=draft input=edit testId="plain" aria-label="Plain"
      input type="password" value=draft input=edit testId="pin" aria-label="PIN"
      text (draft == "" ? "Ready" : "Changed") testId="status"
"#;
    for retained in [2, 16] {
        std::fs::write(
            app.path().join("app.contract"),
            source.to_owned() + &"      text \"Retained\"\n".repeat(retained),
        )
        .unwrap();
        let mut running = Running::app("", app.path());
        assert!(matches!(
            running.host.send(Record::Open("/".into())).result,
            Ok(Answered::Opened(Ok(_)))
        ));
        running.probe("self.stopped=0;addEventListener('beforeinput',e=>{self.stopped++;e.stopPropagation()},true);true");
        let start = std::time::Instant::now();
        let mut failures = Vec::new();
        for (id, text, expected) in [
            ("plain", "meeting notes", JournalDisposition::Keep),
            ("pin", "0731", JournalDisposition::SecureType),
        ] {
            let receipt = running.host.send_journaled(Record::Type {
                test_id: id.into(),
                text: text.into(),
            });
            assert_eq!(
                running.probe(&format!(
                    "document.querySelector('[data-testid={id}]').value"
                )),
                json!(text),
            );
            if !matches!(
                receipt.answer.result,
                Ok(Answered::Input {
                    verdict: exact_session_host::Verdict::Accepted,
                    ..
                })
            ) || receipt.disposition != expected
            {
                failures.push(format!(
                    "{id}: {:?}, {:?}",
                    receipt.disposition, receipt.answer
                ));
            }
        }
        assert_eq!(running.probe("[self.stopped,self.witness]"), json!([2, 2]));
        assert!(failures.is_empty(), "{failures:?}");

        eprintln!(
            "browser typing with {retained} retained labels: two trusted edits and two receipts in {:?}",
            start.elapsed()
        );
    }

    let release = tempfile::tempdir().unwrap();
    let out = release.path().join("site");
    let built = exact_static_web::build(&exact_static_web::Build {
        app: app.path().to_owned(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/reader_input_release.mjs");
    let result = std::process::Command::new("bun")
        .arg(script)
        .arg(out.join("index.html"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn web_lookup_after_an_in_place_edit_and_browser_back() {
    use exact_session_host::{SourcePosition, StyleChange};
    let scratch = tempfile::tempdir().unwrap();
    let app = scratch.path();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Lookup","app":{"id":"example.lookup","name":"Lookup"}}"#,
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        "component App\n  view\n    text \"Badge\" testId=\"badge\" opacity=1\n",
    )
    .unwrap();
    for seed in ["lookup-history", "lookup-history-unchecked"] {
        let mut running = Running::app(seed, app);
        let opened = running.host.send(Record::Open("/".into()));
        assert!(
            matches!(opened.result, Ok(Answered::Opened(Ok(_)))),
            "{opened:?}"
        );
        let launch = running.host.sources.revision().to_owned();
        let lookup = |revision: &str| Record::MountedAt {
            place: SourcePosition {
                file: "app.contract".into(),
                line: 3,
                col: Some(5),
            },
            sites: vec![0],
            source_revision: revision.into(),
        };
        let mounted = |answer: Answer| match answer.result.unwrap() {
            Answered::Mounted(nodes) => {
                assert_eq!(nodes.len(), 1);
                assert_eq!(nodes[0].site, 0);
                assert_eq!(nodes[0].test_id.as_deref(), Some("badge"));
            }
            other => panic!("{other:?}"),
        };
        mounted(running.host.send(lookup(&launch)));
        let edit = running.host.send(Record::SetStyle {
            test_id: "badge".into(),
            property: "opacity".into(),
            value: StyleChange::from("0.5".to_owned()),
        });
        assert!(
            matches!(
                edit.result,
                Ok(Answered::StyleSet(exact_session_host::Applied::Kept))
            ),
            "{edit:?}"
        );
        let live = running.host.sources.revision().to_owned();
        assert_ne!(launch, live);
        assert_eq!(
            running
                .probe("getComputedStyle(document.querySelector('[data-testid=badge]')).opacity"),
            "0.5"
        );
        mounted(running.host.send(lookup(&live)));
        let back = running.host.send(Record::Back);
        assert!(
            matches!(
                back.result,
                Ok(Answered::Input {
                    verdict: exact_session_host::Verdict::Accepted,
                    ..
                })
            ),
            "{back:?}"
        );
        assert_eq!(running.probe("location.search"), "?launch=1");
        assert_eq!(
            running
                .probe("getComputedStyle(document.querySelector('[data-testid=badge]')).opacity"),
            "1"
        );
        assert_eq!(
            running.probe("(()=>{const host=document.body.sessionHost, read=host.mounted;self.lookupCalls=0;host.mounted=sites=>{self.lookupCalls++;return read(sites);};return true;})()"),
            true
        );
        let read = running.host.send(lookup(&live));
        if seed == "lookup-history" {
            let refusal = read.result.unwrap_err();
            assert!(
                refusal.message.contains("reopen the page before lookup"),
                "{refusal:?}"
            );
        } else {
            mounted(read);
            eprintln!("seed rejected: the unchecked read answered stale site numbers on the launch document");
        }
        let stale_calls = u64::from(seed == "lookup-history-unchecked");
        assert_eq!(running.probe("self.lookupCalls"), stale_calls);
        mounted(running.host.send(lookup(&launch)));
        assert_eq!(running.probe("self.lookupCalls"), stale_calls + 1);
        assert!(matches!(
            running.host.send(Record::Close).result,
            Ok(Answered::Closed)
        ));
    }
}

#[test]
fn baseline_reload_restores_launch_revision_for_non_live_selection() {
    use exact_session_host::selection::{PresentedNode, Target};
    let scratch = tempfile::Builder::new()
        .prefix("exws-r2-039-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Reopen","app":{"id":"test.reopen","name":"Reopen"}}"#,
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        "component App\n  state selected = true\n  view\n    text \"A\" testId=\"edit\" color=(selected ? \"note.ink\" : \"black\")\n",
    )
    .unwrap();
    std::fs::write(
        app.join("app.forma"),
        include_str!("../../../../apps/notes/app.forma"),
    )
    .unwrap();
    let transport = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/browser/launch.mjs")
        .canonicalize()
        .unwrap();
    for mode in ["candidate-departed", "dispose-failed"] {
        let mut source = include_str!("../../helper.mjs").replace(
            "'../../tools/browser/launch.mjs'",
            &json!(transport).to_string(),
        );
        source = source.replace(
            "  if(op==='open'){",
            "  if(op==='probe')return evaluate(value);\n  if(op==='open'){",
        );
        match mode {
            "candidate-departed" => {
                let anchor = "  if(replacement?.edit){";
                assert_eq!(source.matches(anchor).count(), 1);
                source = source.replacen(
                    anchor,
                    &format!(
                        "{anchor}\n    if(accepted&&!decideEdit.departed){{decideEdit.departed=true;await evaluate('self.exactSessionDocument=\"departed\"');}}"
                    ),
                    1,
                );
            }
            "dispose-failed" => {
                let anchor = "      await cdp.send('Target.disposeBrowserContext',{browserContextId:before.context});";
                assert_eq!(source.matches(anchor).count(), 1);
                source = source.replacen(
                    anchor,
                    &format!(
                        "      if(!decideReplacement.failedOnce){{decideReplacement.failedOnce=true;throw Error('fixture dispose failed');}}\n{anchor}"
                    ),
                    1,
                );
            }
            _ => unreachable!(),
        }
        let helper = scratch.path().join(format!("helper-{mode}.mjs"));
        std::fs::write(&helper, source).unwrap();
        let mut host = Web::start(&app, scratch.path(), mode, &helper).unwrap();
        let initial_revision = host.launched_sources.revision().to_owned();
        assert!(matches!(
            host.send(Record::Open("/".into())).result,
            Ok(Answered::Opened(Ok(_)))
        ));
        let edited = host.send(Record::SetToken {
            name: "note.ink".into(),
            value: "#b91c1c".into(),
            range: None,
        });
        assert!(
            matches!(edited.result, Ok(Answered::TokenSet(_))),
            "{mode}: {edited:?}"
        );
        let new_revision = host.launched_sources.revision().to_owned();
        assert_ne!(new_revision, initial_revision);

        // Simulate a non-live document (self.exactSessionDocument !== documentId),
        // as occurs after cross-document navigation or history traversal.
        writeln!(
            host.input,
            "{}",
            json!({"probe": "self.exactSessionDocument='non-live-doc';true"})
        )
        .unwrap();
        host.input.flush().unwrap();
        let _ = host.read().unwrap();

        let selected = host.send(Record::SelectNode(SelectionCandidate::Target(
            Target::TestId("edit".into()),
        )));
        let Ok(Answered::SelectionRead(Ok(found))) = selected.result else {
            panic!("{mode}: non-live SelectNode failed: {selected:?}");
        };
        assert_eq!(found.source_revision, new_revision, "{mode}");

        let expected = PresentedNode {
            node: found.node.node.unwrap(),
            site: found.node.site,
            keys: found.node.keys.clone().unwrap(),
            presented: selected.at.presented,
            source_revision: found.source_revision.clone(),
        };
        let style = host.send(Record::Selected {
            expected,
            property: Some("text_color".into()),
        });
        assert!(
            matches!(style.result, Ok(Answered::StyleTrace(ref values)) if values.iter().any(|v| v.value == "#b91c1cff")),
            "{mode}: non-live Selected failed: {style:?}"
        );

        let site = host.send(Record::PublishedSite("edit".into()));
        let Ok(Answered::PublishedSite {
            source_revision, ..
        }) = site.result
        else {
            panic!("{mode}: non-live PublishedSite failed: {site:?}");
        };
        assert_eq!(source_revision, new_revision, "{mode}");

        assert!(matches!(
            host.send(Record::Close).result,
            Ok(Answered::Closed)
        ));
    }
}

#[test]
fn stop_closes_servers_on_quit_failure_and_allows_retry_or_drop() {
    use std::sync::mpsc;
    use std::time::Duration;
    let scratch = tempfile::Builder::new()
        .prefix("exws-r2-061-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
    let transport = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/browser/launch.mjs")
        .canonicalize()
        .unwrap();
    let base = include_str!("../../helper.mjs").replace(
        "'../../tools/browser/launch.mjs'",
        &json!(transport).to_string(),
    );

    // Case 1: quitBrowser fails once (server still closes, closing stays false), then retry succeeds.
    let retry_anchor =
        "if(browser)await quitBrowser(browser,cdp,exited,{kill:()=>browser.kill('SIGKILL')});";
    assert_eq!(base.matches(retry_anchor).count(), 1);
    let retry_helper = scratch.path().join("helper-retry.mjs");
    std::fs::write(
        &retry_helper,
        base.replacen(
            retry_anchor,
            &format!(
                "if(browser&&!stop.failedOnce){{stop.failedOnce=true;throw Error('Chrome '+browser.pid+' did not exit');}}\n    {retry_anchor}"
            ),
            1,
        ),
    )
    .unwrap();
    let mut host = Web::start(&app, scratch.path(), "retry", &retry_helper).unwrap();
    let resources: Value =
        serde_json::from_slice(&std::fs::read(host.dir.join("resources.json")).unwrap()).unwrap();
    let port = resources["port"].as_u64().unwrap() as u16;
    let browser_pid = resources["browser"].as_u64().unwrap();
    assert!(host.send(Record::Close).result.is_err());
    assert!(
        TcpListener::bind(("127.0.0.1", port)).is_ok(),
        "HTTP server leaked after quitBrowser rejected"
    );
    assert!(
        matches!(host.send(Record::Close).result, Ok(Answered::Closed)),
        "retried close must succeed after transient quitBrowser failure"
    );
    assert!(!alive(browser_pid));

    // Case 2: quitBrowser always fails -> Drop must not hang in child.wait().
    let always_helper = scratch.path().join("helper-always.mjs");
    std::fs::write(
        &always_helper,
        base.replacen(
            retry_anchor,
            "if(browser)throw Error('Chrome '+browser.pid+' did not exit');",
            1,
        ),
    )
    .unwrap();
    let mut host = Web::start(&app, scratch.path(), "always", &always_helper).unwrap();
    let resources: Value =
        serde_json::from_slice(&std::fs::read(host.dir.join("resources.json")).unwrap()).unwrap();
    let port = resources["port"].as_u64().unwrap() as u16;
    let browser_pid = resources["browser"].as_u64().unwrap();
    assert!(host.send(Record::Close).result.is_err());
    assert!(
        TcpListener::bind(("127.0.0.1", port)).is_ok(),
        "HTTP server leaked after quitBrowser rejected"
    );
    let (done_tx, done_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        drop(host);
        let _ = done_tx.send(());
    });
    let dropped = done_rx.recv_timeout(Duration::from_secs(5)).is_ok();
    // Terminate the test's own Chromium process whose quitBrowser was deliberately stubbed.
    let _ = Command::new("kill")
        .args(["-9", &browser_pid.to_string()])
        .status();
    assert!(dropped, "Drop for Web hung after quitBrowser failure");
    handle.join().unwrap();
}
