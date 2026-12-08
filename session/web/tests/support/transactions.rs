use super::*;
use exact_session::api::{self, Op, Reply, Request};
use std::fs;
use std::os::unix::net::UnixStream;

fn inject(source: String, anchor: &str, injection: &str) -> String {
    assert_eq!(source.matches(anchor).count(), 1, "{anchor}");
    source.replacen(anchor, &format!("{injection}\n{anchor}"), 1)
}

fn transaction(case: &str, token: bool) {
    let (seed, mutation) = case.split_once('/').unwrap_or((case, ""));
    let count = seed
        .strip_prefix("count-")
        .map(|size| size.parse::<usize>().unwrap());
    let temp = tempfile::Builder::new().prefix("xedit-").tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let app = root.join("app");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Edit","app":{"id":"test.edit","name":"Edit"}}"#,
    )
    .unwrap();
    let ranged = matches!(
        seed,
        "ranged-entry" | "design-rename" | "order-refuse-retry"
    );
    let paired = seed == "paired-rename";
    let original = if ranged {
        "component App\n  state count = 0\n  action increment\n    count = count + 1\n  view\n    button testId=\"edit\" press=increment border-radius=\"control.radius\"\n      text \"A\"\n"
    } else {
        "component App\n  view\n    text \"A\" testId=\"edit\" opacity=1 color=\"note.ink\"\n"
    };
    let contract = app.join("app.contract");
    let conditional = matches!(seed, "conditional" | "replay-token");
    let imported = seed == "import-preimage";
    let import = app.join(if imported {
        "badge.contract"
    } else {
        "other.contract"
    });
    let badge = "component Badge\n  view\n    text \"A\" testId=\"edit\" opacity=1\n";
    let navigates = matches!(
        seed,
        "route-edit" | "route-selection" | "order-back" | "order-selection" | "order-accept-back"
    );
    let input = if imported {
        fs::write(&import, badge).unwrap();
        "use Badge from \"./badge.contract\"\ncomponent App\n  view\n    column\n      Badge()\n"
            .to_owned()
    } else if navigates {
        format!(
            "routes nav\n  tab home \"/\"\n  tab other \"/other\"\n{}",
            original.replace(
                "    text",
                "    main navigationKey=`${top(nav).id}`\n      text"
            )
        )
    } else if seed == "bad-replay" {
        fs::write(&import, "component Other\n  view\n    text \"Other\"\n").unwrap();
        format!("use Other from \"./other.contract\"\n{original}")
    } else if conditional {
        original
            .replace("  view", "  state selected = true\n  view")
            .replace(
                "color=\"note.ink\"",
                "color=(selected ? \"note.ink\" : \"black\")",
            )
    } else {
        original.into()
    };
    let input = if let Some(retained) = count {
        original.replace("    text", "    column\n      text")
            + &"      text \"Retained\"\n".repeat(retained)
    } else {
        input
    };
    fs::write(&contract, &input).unwrap();
    let forma = app.join("app.forma");
    let design = if paired {
        "forma starter\n\ndials\n  accent: color = inherit\n\ntheme\n  note.ink = accent\n"
    } else if ranged {
        "forma starter\n\ndials\n  roundness: length = inherit\n\ntheme\n  control.radius = roundness\n"
    } else {
        include_str!("../../../../apps/notes/app.forma")
    };
    fs::write(&forma, design).unwrap();
    let external = original.replace("\"A\"", "\"B\"");
    let helper = root.join("helper.mjs");
    let transport = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/browser/launch.mjs")
        .canonicalize()
        .unwrap();
    let transport = if matches!(seed, "back" | "back-seed") {
        let history = root.join("history-transport.mjs");
        fs::write(
            &history,
            format!(
                "import {{chromium as select}} from {module};\n\
                 export {{Cdp,quitBrowser}} from {module};\n\
                 export const chromium=()=>select({{needs:['bfcache']}});\n",
                module = json!(transport),
            ),
        )
        .unwrap();
        history
    } else {
        transport
    };
    let helper_source = include_str!("../../helper.mjs");
    let helper_import = "'../../tools/browser/launch.mjs'";
    assert_eq!(helper_source.matches(helper_import).count(), 1);
    let mut source = helper_source.replace(helper_import, &json!(transport).to_string());
    let after_offer = "  if(op==='set_token'){return {token_set:'kept'};}";
    let wire_log = root.join("wire.log");
    if count.is_some() {
        let anchor = "const call=(method,params={})=>cdp.send(method,params,page);";
        assert_eq!(source.matches(anchor).count(), 1);
        source = source.replace(
            anchor,
            &format!(
                r#"const call=(method,params={{}})=>{{
  writeFileSync({},'browser '+method+'\n',{{flag:'a'}});
  return cdp.send(method,params,page);
}};"#,
                json!(wire_log)
            ),
        );
        source = inject(
            source,
            "      const record=JSON.parse(line);",
            &format!(
                r#"      writeFileSync({},'session '+Object.keys(JSON.parse(line))[0]+'\n',{{flag:'a'}});"#,
                json!(wire_log)
            ),
        );
        if mutation == "extra-browser-read" {
            source = inject(source, after_offer, "  await evaluate('0');");
        }
    }

    if mutation == "irreversible" {
        let anchor = "${awaitingEdit.id},${JSON.stringify(css)}";
        assert_eq!(source.matches(anchor).count(), 1);
        source = source.replace(anchor, "undefined,${JSON.stringify(css)}");
        source = inject(
            source,
            "  if(settled==='settled')return {editAcknowledged:true};",
            "  if(settled==='ignored')return {editAcknowledged:true};",
        );
    }
    if paired {
        source = inject(
            source,
            "  if(op==='close'){await stop();return 'closed';}",
            r#"  if(op==='texts'&&value==='snapshot')return {texts:await evaluate(`[
    document.querySelector('style[data-exact-edit-sheet]').textContent,
    getComputedStyle(document.documentElement).colorScheme]`)};"#,
        );
    }
    if ranged {
        source = inject(
            source,
            "  if(op==='close'){await stop();return 'closed';}",
            r#"  if(op==='texts'&&value==='snapshot')return {texts:await evaluate(`(()=>{
    const node=${surface}.node('edit');
    return [document.querySelector('style[data-exact-edit-sheet]').textContent,node.getAttribute('data-exact-layout')??'',node.getAttribute('style')??'',getComputedStyle(node).borderTopLeftRadius];
  })()`)};"#,
        );
    }
    if matches!(seed, "order-back" | "order-selection" | "order-accept-back") {
        source = inject(source, "  if(op==='close'){await stop();return 'closed';}",
            "  if(op==='texts'&&value==='navigator'){const moved=await evaluate(surface+\".open('/other')\");if(moved.Ok!=='/other')throw Error('navigate to /other');return {texts:[]};}");
    }
    match seed {
        "order-departure" | "order-ack" | "order-accept-throw" | "order-accept-eof"
        | "order-accept-back" => {
            let fault = match seed {
                "order-departure" => {
                    r#"const previous=await evaluate('self.exactSessionDocument');
          await call('Page.reload');
          for(let i=0;i<500;i++){
            if(await evaluate(`self.exactSessionDocument!==${JSON.stringify(previous)}&&!!document.body?.sessionHost`))break;
            await new Promise(resolve=>setTimeout(resolve,10));
          }
          if(await evaluate('self.exactSessionDocument')===previous)throw Error('fixture did not reload');"#
                }
                "order-ack" => r#"emit({error:'fixture lost the edit acknowledgement'});continue;"#,
                "order-accept-eof" => r#"break;"#,
                "order-accept-back" => {
                    r#"const history=await call('Page.getNavigationHistory'),entry=history.entries[history.currentIndex-1];
          await call('Page.navigateToHistoryEntry',{entryId:entry.id});
          await settleTraversal(entry.url);
          if(await evaluate('self.exactSessionDocument')!==documentId)throw Error('fixture did not traverse in the same document');"#
                }
                _ => {
                    r#"await evaluate(`(()=>{
            const host=${surface}, finish=host.finishEdit;
            host.finishEdit=(id,accepted)=>{
              finish(id,accepted);
              host.node('edit').style.opacity='0.25';
              throw Error('fixture authoring threw after clearing the offer');
            };
          })()`);"#
                }
            };
            source = inject(
                source,
                "        const decision=await decideEdit(id,accept);",
                &format!(
                    "        if(accept&&!decideEdit.fixture){{decideEdit.fixture=true;{fault}}}"
                ),
            );
        }
        "order-back" => {
            source = inject(
                source,
                after_offer,
                r#"  const previous=await evaluate('self.exactSessionDocument');
  const history=await call('Page.getNavigationHistory'),entry=history.entries[history.currentIndex-1];
  await call('Page.navigateToHistoryEntry',{entryId:entry.id});
  await settleTraversal(entry.url);
  if(await evaluate('self.exactSessionDocument')!==previous)throw Error('fixture did not traverse in the same document');"#,
            );
        }
        "order-refuse-retry" => {
            source = inject(
                source,
                after_offer,
                &format!(
                    r#"  await evaluate("document.body.querySelectorAll=()=>{{throw Error('fixture cannot restore styles')}}");
  (await import('node:fs')).unlinkSync({});"#,
                    json!(contract.with_added_extension("edit"))
                ),
            );
            source = inject(
                source,
                "    await call('Page.reload');",
                r#"  if(!recoverRefusal.failed){recoverRefusal.failed=true;throw Error('fixture reload refused once');}"#,
            );
        }
        "order-replay" if mutation == "before-handoff" => {
            source = inject(source, "        if(replacement)await decideReplacement(record.finish_replay);",
                "        if(record.finish_replay&&!decideReplacement.failed){decideReplacement.failed=true;throw Error('fixture could not start the handoff');}");
        }
        "order-replay" => {
            source = inject(source, "async function stop(){", "let fixtureIncumbent;");
            source = inject(source, "  await stopServing(server);", "  if(fixtureIncumbent&&fixtureIncumbent!==server&&fixtureIncumbent.listening)await stopServing(fixtureIncumbent);");
            source = inject(
                source,
                "  const before=replacement;",
                r#"  if(accept&&!decideReplacement.failed){
    decideReplacement.failed=true;
    fixtureIncumbent=replacement.server;
    const send=cdp.send.bind(cdp);
    cdp.send=(method,...args)=>{
      cdp.send=send;
      if(method!=='Target.disposeBrowserContext')throw Error('fixture expected to dispose the incumbent');
      throw Error('fixture could not dispose the incumbent');
    };
  }"#,
            );
        }
        "order-malformed" => {
            source = inject(
                source,
                "      emit({at,result:{Ok:result},offer:awaitingEdit?.id,offer_url,...receipt});",
                r#"      if(result.style_set&&!act.malformed){
        act.malformed=true;
        if(await evaluate(surface+".style('edit','opacity')")!=='0.5')throw Error('fixture offer never painted');
        emit({at,result:'malformed offer answer'});continue;
      }"#,
            );
        }
        "order-selection" => {
            source = inject(
                source,
                "  return picked;",
                r#"  if(candidate.target.test_id==='edit'&&await evaluate(surface+".frame().url")==='/other'){
    const moved=await evaluate(surface+".open('/')");
    if(moved.Ok!=='/')throw Error('fixture failed to navigate after selecting');
  }"#,
            );
        }
        "order-stage" => {}
        _ if count.is_some() => {}
        "import-preimage" | "ranged-entry" => {
            let (file, text) = if imported {
                (&import, badge.replace("opacity=1", "opacity=0.8"))
            } else {
                (&contract, external.clone())
            };
            source = inject(
                source,
                after_offer,
                &format!("  writeFileSync({},{});", json!(file), json!(text)),
            );
        }
        "paired-rename" => {
            source = inject(
                source,
                after_offer,
                &format!(
                    r#"  const paired=await evaluate("document.querySelector('style[data-exact-edit-sheet]').textContent.includes('html{{color-scheme:light dark}}')&&getComputedStyle(document.documentElement).colorScheme==='light dark'");
  if(!paired)throw Error('the first pair did not install its document scheme');
  (await import('node:fs')).unlinkSync({});"#,
                    json!(forma.with_added_extension("edit"))
                ),
            );
        }
        "design-rename" => {
            let snapshot = r#"(() => {
                const node=document.body.sessionHost.node('edit');
                return [document.querySelector('style[data-exact-edit-sheet]').textContent,node.getAttribute('data-exact-layout'),getComputedStyle(node).borderTopLeftRadius];
            })()"#;
            source = inject(
                source,
                "  const {styles,sites,edit_css:css,dial_sites:dialSites}=value.publication;",
                &format!("  const oldDocument=await evaluate({});", json!(snapshot)),
            );
            source = inject(
                source,
                after_offer,
                &format!(
                    r#"  const observed=await evaluate({});
  if(observed[0]===oldDocument[0]||observed[1]===oldDocument[1]||observed[2]!=='12px')throw Error('the candidate style, sheet and marker must reach the document: '+JSON.stringify([observed,oldDocument]));
  (await import('node:fs')).unlinkSync({});"#,
                    json!(snapshot),
                    json!(forma.with_added_extension("edit"))
                ),
            );
        }
        "reload" => {
            source = inject(
                source,
                after_offer,
                &format!(
                    "  if(value.value==='0.5'){{\n    await evaluate(\"document.body.querySelectorAll=()=>{{throw Error('fixture cannot restore styles')}}\");\n    (await import('node:fs')).unlinkSync({});\n  }}",
                    json!(contract.with_added_extension("edit"))
                ),
            );
        }
        "late" => {
            let probe = r#"  if(value.value==='0.5'){
    await evaluate(surface+".finishEdit(1,false)");
    if(await evaluate(surface+".style('edit','opacity')")!=='0.5')throw Error('a prior refusal undid the current offer');
  }"#;
            let probe = if mutation == "wrong-id" {
                probe.replace(
                    ".finishEdit(1,false)",
                    r#".finishEdit("+awaitingEdit.id+",false)"#,
                )
            } else {
                probe.into()
            };
            source = inject(source, after_offer, &probe);
        }
        "back" | "back-seed" => {
            source = inject(
                source,
                "const surface='document.body.sessionHost';",
                "let offeredDocument;",
            );
            source = inject(
                source,
                "      await call('Page.navigate',{url:destination});",
                r#"      await call('Page.navigate',{url:destination+'?previous=1'});
      await (typeof settleTraversal==='function'?settleTraversal(destination+'?previous=1'):settle());"#,
            );
            source = inject(
                source,
                after_offer,
                r#"  offeredDocument=await evaluate('self.exactSessionDocument');
  const history=await call('Page.getNavigationHistory'),previous=history.entries[history.currentIndex-1];
  if(!previous?.url.endsWith('?previous=1'))throw Error('the earlier app entry was not recorded');
  await call('Page.navigateToHistoryEntry',{entryId:previous.id});
  await settleTraversal(previous.url);"#,
            );
            source = inject(
                source,
                "  if(op==='close'){await stop();return 'closed';}",
                r#"  if(op==='texts'&&value==='return-to-offer'){
    const history=await call('Page.getNavigationHistory'),next=history.entries[history.currentIndex+1];
    await call('Page.navigateToHistoryEntry',{entryId:next.id});
    if(await settleTraversal(next.url)!==offeredDocument)throw Error('Chrome did not restore the offered document from its back-forward cache');
    return {texts:[await evaluate(surface+".style('edit','opacity')")]};
  }"#,
            );
            if seed == "back-seed" {
                source = inject(
                    source,
                    "  const settled=await finishEdit(offer,accepted).catch(error=>{",
                    "  parkedDecisions.delete(id);",
                );
            }
        }
        "wrong-style-answer" => {
            let answer = if mutation == "closed" {
                source = inject(
                    source,
                    "const surface='document.body.sessionHost';",
                    "let falseClose;",
                );
                source = inject(
                    source,
                    "      if(record!=='close')await recoverRefusal(lines);",
                    "      if(falseClose&&record?.style)clearTimeout(falseClose);",
                );
                r#"      if(record.set_style&&result.style_set){
        falseClose=setTimeout(async()=>{await stop();process.exit(0);},1500);
        emit({at,result:{Ok:'closed'},offer:awaitingEdit?.id,offer_url});
        continue;
      }"#
            } else {
                "      if(record.set_style&&result.style_set){result.token_set=result.style_set;delete result.style_set;}"
            };
            source = inject(source, "      if(result.token_set==='reopen'){", answer);
        }
        "preimage" | "selected-refusal" => {
            source = inject(
                source,
                "  if(op==='set_token'){return {token_set:'kept'};}",
                &format!("  writeFileSync({},{});", json!(contract), json!(external)),
            );
        }
        "rename" => {
            let stage = contract.with_added_extension("edit");
            source = inject(
                source,
                "  if(op==='set_token'){return {token_set:'kept'};}",
                &format!("  (await import('node:fs')).unlinkSync({});", json!(stage)),
            );
        }
        "observation" | "observation-save" => {
            let failure = if seed == "observation-save" {
                format!("writeFileSync({},{});", json!(contract), json!(external))
            } else {
                String::new()
            };
            let (path, preimage) = if token {
                (&forma, design)
            } else {
                (&contract, input.as_str())
            };
            source = inject(
                source,
                "  if(!booted)return {at,url:'/',work:[]};",
                &format!(
                    "  if(awaitingEdit){{if(readFileSync({},'utf8')!=={})throw Error('the file was renamed before frame observation');{failure}throw Error('fixture URL observation refused');}}",
                    json!(path),
                    json!(preimage),
                ),
            );
            if token {
                source = inject(
                    source,
                    "  if(op==='set_token'){return {token_set:'kept'};}",
                    &format!(
                        "  if(readFileSync({},'utf8')!=={})throw Error('the token was saved during its offer');",
                        json!(forma),
                        json!(design)
                    ),
                );
            }
        }
        "route-edit" | "route-selection" => {
            source = inject(
                source,
                "  if(op==='close'){await stop();return 'closed';}",
                "  if(op==='texts'&&value==='navigator'&&generation===1){const moved=await evaluate(surface+\".open('/other')\");if(moved.Ok!=='/other')throw Error('navigate to /other');return {texts:[]};}",
            );
        }
        "" | "conditional" | "earlier" | "bad-replay" | "replay-kept" | "replay-token"
        | "missing-forma" => {}
        _ => panic!("unknown transaction seed"),
    }
    if mutation == "launch-reload" {
        let anchor = "  server.setPublication(join(dir,name));";
        assert_eq!(source.matches(anchor).count(), 1);
        source = source.replace(anchor, "  server.resetPublication();");
    }
    fs::write(&helper, source).unwrap();
    let hosts = exact_session_host::Hosts::default().carrier_with_in_place_style(
        "web",
        std::sync::Arc::new(move |app, dir| {
            let host = Web::start(app, dir.parent().unwrap(), "web", &helper)?;
            Ok(Box::new(host))
        }),
    );
    let dir = root.join("session");
    let exact_session::Started::New(running) = exact_session::start_for(
        Some(&app),
        &dir,
        exact_session::core_engine_for(&app, &dir),
        hosts,
    )
    .unwrap() else {
        panic!("the isolated session must start");
    };
    let mut socket = BufReader::new(UnixStream::connect(exact_session::socket(&dir)).unwrap());
    let mut seq = 0;
    let mut call = |op| -> Reply {
        seq += 1;
        api::send(socket.get_mut(), &Request { seq, op }).unwrap();
        api::receive(&mut socket).unwrap().unwrap()
    };
    let host = |record: Record| Op::Host {
        host: "web".into(),
        record: serde_json::to_value(record).unwrap(),
    };
    let read = |reply: Reply| {
        let api::Answer::Host(value) = reply.result.unwrap() else {
            panic!("expected a host answer");
        };
        value
    };
    let port = || {
        let resources: Value =
            serde_json::from_slice(&fs::read(dir.join("web/resources.json")).unwrap()).unwrap();
        resources["port"].as_u64().unwrap()
    };
    let opened = call(host(Record::Open("/".into())));
    let mut previous_port = conditional.then(port);
    let mut checkpoint = opened.checkpoint;
    assert!(opened.result.is_ok());
    let style = Record::Style {
        test_id: "edit".into(),
        property: if ranged {
            "border_radius_top_left"
        } else if token {
            "text_color"
        } else {
            "opacity"
        }
        .into(),
    };
    let source_revision = Record::SelectNode(exact_session_host::selection::Candidate::Target(
        exact_session_host::selection::Target::TestId("edit".into()),
    ));
    let style_edit = |value: &str| {
        host(Record::SetStyle {
            test_id: "edit".into(),
            property: "opacity".into(),
            value: value.into(),
        })
    };
    if matches!(seed, "reload" | "late") {
        let accepted = call(style_edit("0.7"));
        assert!(
            matches!(accepted.result, Ok(api::Answer::Edited { .. })),
            "{accepted:?}"
        );
        checkpoint = accepted.checkpoint;
    }
    if seed == "reload" {
        let accepted = call(host(Record::set_token("note.ink".into(), "#b91c1c".into())));
        assert!(
            matches!(accepted.result, Ok(api::Answer::Edited { .. })),
            "{accepted:?}"
        );
        checkpoint = accepted.checkpoint;
    }
    use exact_session_host::selection::{Query, Target};
    let saved_selection = if matches!(seed, "import-preimage" | "selected-refusal") {
        let selection = call(Op::Selection {
            host: Some("web".into()),
            query: Query::Select(Target::TestId("edit".into())),
        });
        checkpoint = selection.checkpoint;
        Some(serde_json::to_value(selection.result.unwrap()).unwrap())
    } else {
        None
    };
    let read_doc = || host(Record::Texts("snapshot".into()));
    let before_doc = (ranged || paired).then(|| read(call(read_doc()))["result"].clone());
    let shown = read(call(host(style.clone())));
    let selected = read(call(host(source_revision.clone())))["result"]["Ok"]["selection_read"]
        ["Ok"]["source_revision"]
        .clone();
    assert!(selected.is_string(), "{selected:?}");
    let receipt = read(call(host(Record::Build)));
    let revision = exact_session_host::revision(&app).unwrap();
    if navigates {
        let moved = read(call(host(Record::Texts("navigator".into()))));
        assert_eq!(moved["result"]["Ok"]["texts"], json!([]));
        assert_eq!(
            read(call(host(Record::Url)))["result"]["Ok"]["url"],
            "/other"
        );
    }
    if seed == "order-stage" {
        fs::write(contract.with_added_extension("edit"), "orphaned candidate").unwrap();
    }
    if seed == "order-replay" {
        let moved = call(host(Record::Open("/".into())));
        assert_ne!(moved.checkpoint, checkpoint);
        let before_port = port();
        let reopen = || Op::ReopenHost {
            host: "web".into(),
            checkpoint: checkpoint.clone(),
        };
        let attempted = call(reopen());
        let observed = call(host(style.clone()));
        let after_port = port();
        let retried = call(reopen());
        call(Op::Close).result.unwrap();
        running.join();
        let refusal = attempted.result.expect_err("failed handoff must refuse");
        let step = if mutation == "before-handoff" {
            "start the handoff"
        } else {
            "dispose the incumbent"
        };
        assert!(
            refusal
                .message
                .contains(&format!("fixture could not {step}")),
            "{refusal:?}"
        );
        assert_eq!(attempted.checkpoint, moved.checkpoint);
        assert_eq!(observed.checkpoint, moved.checkpoint);
        assert_eq!(read(observed)["result"]["Ok"]["style"], "1");
        assert_eq!(before_port, after_port);
        assert!(
            matches!(retried.result, Ok(api::Answer::Url(_))),
            "{retried:?}"
        );
        assert_eq!(retried.checkpoint, checkpoint);
        return;
    }
    if count.is_some() {
        fs::write(&wire_log, "").unwrap();
    }
    let edit_started = std::time::Instant::now();
    let changed = if matches!(seed, "route-selection" | "order-selection") {
        call(Op::Selection {
            host: Some("web".into()),
            query: Query::Select(Target::TestId("edit".into())),
        })
    } else if seed == "selected-refusal" {
        call(Op::EditStyle {
            host: Some("web".into()),
            test_id: None,
            property: "opacity".into(),
            value: "0.5".into(),
            expect: Some("1".into()),
        })
    } else {
        call(host(if ranged {
            Record::SetToken {
                name: "roundness".into(),
                value: "12px".into(),
                range: Some(exact_session_host::DialRange {
                    bounds: "0px..24px".into(),
                    step: None,
                }),
            }
        } else if paired {
            Record::set_token("accent".into(), "light-dark(#245f93, #8ec8fa)".into())
        } else if token {
            Record::SetToken {
                name: "note.ink".into(),
                value: "#b91c1c".into(),
                range: None,
            }
        } else {
            Record::SetStyle {
                test_id: "edit".into(),
                property: "opacity".into(),
                value: "0.5".into(),
            }
        }))
    };
    if let Some(retained) = count {
        let elapsed = edit_started.elapsed();
        let traffic = fs::read_to_string(wire_log).unwrap();
        let legs: Vec<_> = traffic
            .lines()
            .filter(|line| line.starts_with("session "))
            .collect();
        let calls: Vec<_> = traffic
            .lines()
            .filter(|line| line.starts_with("browser "))
            .collect();
        let live = read(call(host(style)));
        call(Op::Close).result.unwrap();
        running.join();
        assert!(
            matches!(changed.result, Ok(api::Answer::Edited { .. })),
            "{changed:?}"
        );
        assert_eq!(
            live["result"]["Ok"]["style"],
            if token { "#b91c1cff" } else { "0.5" }
        );
        assert_eq!(
            legs,
            [
                if token {
                    "session set_token"
                } else {
                    "session set_style"
                },
                "session position",
                "session edit_decision"
            ]
        );
        let ordinary = ["browser Runtime.evaluate"; 4];
        if mutation == "extra-browser-read" {
            assert_ne!(
                calls, ordinary,
                "the bound must refuse a redundant browser read"
            );
            assert_eq!(calls, ["browser Runtime.evaluate"; 5]);
        } else {
            assert_eq!(calls, ordinary);
        }
        eprintln!(
            "{case}, {retained} retained: {} session exchanges and {} browser calls in {:.2?}",
            legs.len(),
            calls.len(),
            elapsed
        );
        return;
    }
    if seed.starts_with("order-") {
        let restored_doc = if seed == "order-refuse-retry" {
            let build = read(call(host(Record::Build)));
            assert_eq!(build["result"], receipt["result"]);
            Some(read(call(read_doc()))["result"].clone())
        } else {
            None
        };
        let observed = call(host(style.clone()));
        let observed_at = observed.checkpoint.clone();
        let shown_after = read(observed)["result"]["Ok"]["style"].clone();
        let url_after = read(call(host(Record::Url)))["result"]["Ok"]["url"].clone();
        let bytes = fs::read_to_string(&contract).unwrap();
        call(Op::Close).result.unwrap();
        running.join();
        match seed {
            "order-departure" | "order-ack" | "order-accept-throw" | "order-accept-eof"
            | "order-accept-back" => {
                let Ok(api::Answer::Edited { host, .. }) = changed.result else {
                    panic!("the already saved edit must be reported: {changed:?}");
                };
                assert_eq!(
                    shown_after, "0.5",
                    "accepted source must be restored to the page"
                );
                assert_eq!(
                    host["result"]["Ok"]["style_set"], "reopen",
                    "report the page reload"
                );
                assert!(bytes.contains("opacity=0.5"));
                assert_ne!(changed.checkpoint, checkpoint);
                assert_eq!(observed_at, changed.checkpoint);
                assert_eq!(
                    url_after,
                    if seed == "order-accept-back" {
                        "/other"
                    } else {
                        "/"
                    }
                );
            }
            "order-stage" => {
                assert!(
                    matches!(changed.result, Ok(api::Answer::Edited { .. })),
                    "{changed:?}"
                );
                assert_eq!(shown_after, "0.5");
                assert!(bytes.contains("opacity=0.5"));
            }
            "order-selection" => {
                assert!(
                    matches!(&changed.result, Ok(api::Answer::Selection(Err(message))) if message.contains("presentation changed")),
                    "{changed:?}"
                );
                assert_eq!(observed_at, checkpoint);
                assert_eq!(bytes, input);
            }
            _ => {
                let reason = format!("{:?}", changed.result);
                assert!(
                    reason.contains(match seed {
                        "order-back" => "document changed",
                        "order-malformed" => "Web answer",
                        _ => "fixture reload refused once",
                    }),
                    "{reason}"
                );
                assert_eq!(
                    shown_after, shown["result"]["Ok"]["style"],
                    "the page returns to the accepted publication"
                );
                if let Some((restored, before)) = restored_doc.zip(before_doc) {
                    let fields = |doc: Value| {
                        let texts = doc["Ok"]["texts"].as_array().unwrap();
                        let mut style: Vec<_> = texts[2].as_str().unwrap().split(';').collect();
                        style.sort_unstable();
                        json!([texts[0], texts[1], style, texts[3]])
                    };
                    assert_eq!(
                        fields(restored),
                        fields(before),
                        "accepted sheet, markers and styles"
                    );
                }
                assert_eq!(observed_at, checkpoint);
                assert_eq!(bytes, input);
            }
        }
        return;
    }
    if matches!(seed, "back" | "back-seed") {
        assert!(
            format!("{:?}", changed.result).contains("document changed"),
            "{changed:?}"
        );
        assert_eq!(changed.checkpoint, checkpoint);
        let returned = read(call(host(Record::Texts("return-to-offer".into()))));
        let expected = if seed == "back-seed" { "0.5" } else { "1" };
        let actual = &returned["result"]["Ok"]["texts"];
        assert_eq!(
            actual,
            &json!([expected]),
            "the cached document's settled value: {returned}"
        );
        call(Op::Close).result.unwrap();
        running.join();
        return;
    }
    if seed == "missing-forma" {
        assert!(
            matches!(changed.result, Ok(api::Answer::Edited { .. })),
            "{changed:?}"
        );
        let kept = forma.with_added_extension("saved");
        let reopen = || Op::ReopenHost {
            host: "web".into(),
            checkpoint: changed.checkpoint.clone(),
        };
        fs::rename(&forma, &kept).unwrap();
        let refused = call(reopen());
        assert!(refused.result.unwrap_err().message.contains("app.forma"));
        let preserved = call(host(style.clone()));
        assert_eq!(preserved.checkpoint, changed.checkpoint);
        assert_eq!(read(preserved)["result"]["Ok"]["style"], "0.5");
        fs::rename(&kept, &forma).unwrap();
        let retried = call(reopen());
        assert!(
            matches!(retried.result, Ok(api::Answer::Url(ref url)) if url == "/"),
            "{retried:?}"
        );
        assert_eq!(retried.checkpoint, changed.checkpoint);
        call(Op::Close).result.unwrap();
        running.join();
        return;
    }
    if let Some(saved) = saved_selection {
        let current = call(Op::Selection {
            host: Some("web".into()),
            query: Query::Current,
        });
        assert_eq!(current.checkpoint, checkpoint, "selection checkpoint");
        let observed = serde_json::to_value(current.result).unwrap();
        if mutation == "irreversible" && seed == "selected-refusal" {
            assert_ne!(
                observed["Ok"], saved,
                "the seed displaced the selected range"
            );
        } else if mutation != "irreversible" {
            assert_eq!(
                observed["Ok"], saved,
                "selection identity, range, and revision"
            );
        }
    }
    if seed == "late" {
        let shown = read(call(host(style)));
        if mutation == "wrong-id" {
            let reason = format!("{:?}", changed.result);
            assert!(
                reason.contains("a prior refusal undid the current offer"),
                "{reason}"
            );
            assert_eq!(shown["result"]["Ok"]["style"], "0.7");
            assert_eq!(changed.checkpoint, checkpoint);
            eprintln!("wrong decision identity seed refused: {reason}");
        } else {
            assert!(
                matches!(changed.result, Ok(api::Answer::Edited { .. })),
                "{changed:?}"
            );
            assert_eq!(shown["result"]["Ok"]["style"], "0.5");
        }
        call(Op::Close).result.unwrap();
        running.join();
        return;
    }
    let reopening = match seed {
        "earlier" => Some(checkpoint.clone()),
        "replay-kept" | "replay-token" | "route-edit" | "route-selection" => {
            Some(changed.checkpoint.clone())
        }
        "bad-replay" => {
            fs::write(&import, "this import no longer compiles\n").unwrap();
            Some(changed.checkpoint.clone())
        }
        _ => None,
    };
    if seed == "replay-token" {
        previous_port = Some(port());
    }
    let reopened = reopening.map(|checkpoint| {
        call(Op::ReopenHost {
            host: "web".into(),
            checkpoint,
        })
    });
    if seed == "reload" {
        let color = read(call(host(Record::Style {
            test_id: "edit".into(),
            property: "text_color".into(),
        })));
        let wanted = if mutation == "launch-reload" {
            "#1d4ed8ff"
        } else {
            "#b91c1cff"
        };
        assert_eq!(
            color["result"]["Ok"]["style"], wanted,
            "the colour identifies the publication that reloaded"
        );
    }
    if let Some(before) = before_doc {
        let after = read(call(read_doc()))["result"].clone();
        if paired {
            assert_eq!(before["Ok"]["texts"][1], "normal");
            assert_eq!(
                after["Ok"]["texts"][1],
                if mutation == "irreversible" {
                    "light dark"
                } else {
                    "normal"
                }
            );
            assert_eq!(
                after["Ok"]["texts"][0]
                    .as_str()
                    .unwrap()
                    .contains("html{color-scheme:light dark}"),
                mutation == "irreversible",
                "the first paired colour's scheme declaration after refusal"
            );
        }
        if mutation == "irreversible" {
            assert_ne!(
                after, before,
                "the seed leaked the stylesheet, marker and declaration"
            );
        } else {
            assert_eq!(
                after, before,
                "stylesheet, marker, declaration and computed value on refusal"
            );
        }
    }
    let after_url = read(call(host(Record::Url)))["result"]["Ok"]["url"].clone();
    let after = call(host(style));
    let after_checkpoint = after.checkpoint.clone();
    let after_style = read(after);
    let after_receipt = read(call(host(Record::Build)));
    let after_selected = read(call(host(source_revision)))["result"]["Ok"]["selection_read"]["Ok"]
        ["source_revision"]
        .clone();
    let after_contract = fs::read_to_string(contract).unwrap();
    let after_forma = fs::read_to_string(forma).unwrap();
    let after_revision = exact_session_host::revision(&app).unwrap();
    let lease_transfer = previous_port.map(|initial| {
        let active = port();
        let registry = exact_session_host::lease::Registry::machine().unwrap();
        let leases = registry.list().unwrap();
        let leased = |port| {
            leases.iter().any(|lease| {
                lease.resource == format!("port:{port}")
                    && Path::new(&lease.holder.app) == app
                    && lease.alive
            })
        };
        (active != initial, leased(initial), leased(active))
    });
    call(Op::Close).result.unwrap();
    running.join();

    if navigates {
        assert!(changed.result.is_ok(), "{changed:?}");
        let reopened = reopened.unwrap();
        assert!(
            matches!(reopened.result, Ok(api::Answer::Url(ref url)) if url == "/other"),
            "{reopened:?}"
        );
        assert_eq!(after_url, "/other");
        assert_eq!(after_checkpoint, changed.checkpoint);
        assert_eq!(
            after_style["result"]["Ok"]["style"],
            if seed == "route-edit" { "0.5" } else { "1" }
        );
        return;
    }
    if matches!(seed, "replay-kept" | "replay-token") {
        let reopened = reopened.unwrap();
        assert!(
            matches!(reopened.result, Ok(api::Answer::Url(ref url)) if url == "/"),
            "{reopened:?}"
        );
        assert_eq!(after_checkpoint, changed.checkpoint);
        assert_eq!(after_selected, after_revision);
        if !conditional {
            assert_eq!(after_style["result"]["Ok"]["style"], "0.5");
            return;
        }
    } else if let Some(reopened) = reopened {
        assert!(
            matches!(changed.result, Ok(api::Answer::Edited { .. })),
            "{changed:?}"
        );
        assert_eq!(
            after_checkpoint, changed.checkpoint,
            "a refused replay preserves the edit checkpoint"
        );
        assert_eq!(
            after_style["result"]["Ok"]["style"], "0.5",
            "a refused replay preserves the live edit"
        );
        assert!(after_contract.contains("opacity=0.5"));
        let refusal = reopened.result.expect_err("the checkpoint must refuse");
        assert_eq!(refusal.code, api::Code::NotReproduced);
        assert!(
            refusal.message.contains(if seed == "earlier" {
                "app.contract"
            } else {
                "other.contract"
            }),
            "{refusal:?}"
        );
        let api::Answer::Edited { design, .. } = changed.result.unwrap() else {
            unreachable!()
        };
        if seed == "earlier" {
            assert_eq!(after_selected, design);
        } else {
            assert_ne!(
                after_selected, selected,
                "the accepted entry edit advances the source graph"
            );
        }
        return;
    }
    if let Some(transfer) = lease_transfer {
        assert_eq!(
            transfer,
            (true, false, true),
            "the active replacement owns its listener lease"
        );
    }
    if conditional {
        assert_eq!(
            after_style["result"]["Ok"]["style"], "#b91c1cff",
            "the token edit reaches the installed colour"
        );
        let api::Answer::Edited { host, .. } = changed.result.unwrap() else {
            panic!("the conditional token edit must be saved");
        };
        assert_eq!(host["result"]["Ok"]["token_set"], "reopen");
        assert!(after_forma.contains("#b91c1c"));
        assert_eq!(after_selected, after_revision);
        assert_ne!(after_checkpoint, checkpoint);
        return;
    }
    if seed.is_empty() {
        assert!(
            matches!(changed.result, Ok(api::Answer::Edited { .. })),
            "{changed:?}"
        );
        assert_ne!(after_style, shown);
        assert_ne!(after_receipt, receipt);
        assert_ne!(after_revision, revision);
        assert_eq!(after_selected, after_revision);
        assert_ne!(after_checkpoint, checkpoint);
        return;
    }
    if matches!(
        seed,
        "import-preimage"
            | "ranged-entry"
            | "design-rename"
            | "paired-rename"
            | "selected-refusal"
            | "reload"
            | "back"
    ) {
        let refusal = format!("{:?}", changed.result);
        let named = match seed {
            "import-preimage" => "badge.contract",
            "ranged-entry" | "selected-refusal" | "reload" => "app.contract",
            "design-rename" | "paired-rename" => "app.forma",
            _ => "document changed",
        };
        assert!(
            matches!(&changed.result, Err(refused) if refused.code == api::Code::EditRefused)
                && refusal.contains(named),
            "{refusal}"
        );
        if mutation == "irreversible" || mutation == "launch-reload" {
            assert_ne!(
                after_style["result"], shown["result"],
                "the seed leaks a different page value"
            );
            eprintln!("{case} refused by the retained page value check");
        } else {
            assert_eq!(
                after_style["result"], shown["result"],
                "page value on refusal"
            );
        }
        if seed != "back" {
            assert_eq!(after_checkpoint, checkpoint);
            assert_eq!(after_receipt["result"], receipt["result"]);
        }
        assert_eq!(after_selected, selected);
        if imported {
            assert_eq!(
                fs::read_to_string(import).unwrap(),
                badge.replace("opacity=1", "opacity=0.8")
            );
        }
        if ranged || paired {
            assert_eq!(after_forma, design);
            assert_eq!(
                after_contract,
                if seed == "ranged-entry" {
                    &external
                } else {
                    &input
                }
                .as_str()
            );
        }
        return;
    }
    if seed == "wrong-style-answer" {
        assert_eq!(
            after_style["result"], shown["result"],
            "the wrong reply left its style offer visible"
        );
        assert_eq!(after_contract, input);
        assert_eq!(after_checkpoint, checkpoint);
        let refusal = read(changed);
        assert_eq!(refusal["result"]["Err"]["id"], "session.refused");
        assert!(
            refusal["result"]["Err"]["message"]
                .as_str()
                .unwrap()
                .contains(if mutation == "closed" {
                    "Closed"
                } else {
                    "TokenSet"
                }),
            "{refusal}"
        );
        return;
    }
    let refusal = format!("{:?}", changed.result);
    let step = match seed {
        "preimage" => "the source changed",
        "rename" => "app.contract",
        _ => "URL",
    };
    assert!(refusal.contains(step), "{refusal}");
    if matches!(seed, "observation" | "observation-save") {
        assert!(
            refusal.contains("fixture URL observation refused"),
            "{refusal}"
        );
    }
    assert_eq!(
        after_style["result"], shown["result"],
        "page value on refusal"
    );
    assert_eq!(after_receipt, receipt, "build receipt on refusal");
    assert_eq!(after_selected, selected, "design revision on refusal");
    assert_eq!(after_checkpoint, checkpoint, "journal on refusal");
    assert_eq!(
        after_contract,
        if matches!(seed, "preimage" | "observation-save") {
            &external
        } else {
            original
        }
    );
    assert_eq!(after_forma, design);
    if !matches!(seed, "preimage" | "observation-save") {
        assert_eq!(after_revision, revision);
    }
}

#[test]
fn edit_transaction_rejects_an_offer_with_the_wrong_reply_kind() {
    transaction("wrong-style-answer", false);
}

#[test]
fn a_closed_reply_to_a_style_offer_leaves_the_helper_available() {
    transaction("wrong-style-answer/closed", false);
}

#[test]
fn edit_transaction_refuses_a_save_between_offer_and_rename() {
    transaction("preimage", false);
}

#[test]
fn edit_transaction_refuses_a_style_when_frame_observation_fails() {
    transaction("observation", false);
}

#[test]
fn edit_transaction_refuses_a_token_when_frame_observation_fails() {
    transaction("observation", true);
}

#[test]
fn edit_transaction_accepts_real_source_and_token_offers() {
    transaction("", false);
    transaction("", true);
}

#[test]
fn conditional_token_reopens_with_the_saved_colour() {
    transaction("conditional", true);
}

#[test]
fn checkpoint_before_a_saved_edit_refuses_and_names_the_source() {
    transaction("earlier", false);
}

#[test]
fn checkpoint_replay_with_a_broken_import_preserves_the_live_page_and_journal() {
    transaction("bad-replay", false);
}

#[test]
fn checkpoint_replays_a_kept_edit_and_the_new_baseline_of_a_reopened_token() {
    transaction("replay-kept", false);
    transaction("replay-token", true);
}

#[test]
fn an_edit_checkpoint_reopens_at_the_in_page_url() {
    transaction("route-edit", false);
}

#[test]
fn a_selection_checkpoint_reopens_at_the_in_page_url() {
    transaction("route-selection", false);
}

#[test]
fn edit_transaction_refuses_when_the_staged_rename_fails() {
    transaction("rename", false);
}

#[test]
fn edit_transaction_preserves_an_external_save_during_refusal() {
    transaction("observation-save", false);
}

#[test]
fn imported_offer_refuses_an_external_save_and_preserves_selection() {
    transaction("import-preimage", false);
    transaction("import-preimage/irreversible", false);
}

#[test]
fn ranged_dial_refuses_a_source_change_during_its_offer() {
    transaction("ranged-entry", true);
}

#[test]
fn failed_design_rename_restores_the_document_offer() {
    transaction("design-rename", true);
    transaction("design-rename/irreversible", true);
}

#[test]
fn refused_edit_preserves_selected_range_and_revision() {
    transaction("selected-refusal", false);
    transaction("selected-refusal/irreversible", false);
}

#[test]
fn missing_design_refuses_checkpoint_replay_and_allows_retry() {
    transaction("missing-forma", false);
}

#[test]
fn a_refusal_reload_serves_the_last_two_accepted_edits() {
    transaction("reload", false);
    transaction("reload/launch-reload", false);
}

#[test]
fn a_late_refusal_cannot_undo_a_new_offer() {
    transaction("late", false);
    transaction("late/wrong-id", false);
}

#[test]
fn back_after_leaving_an_undecided_offer_restores_its_document() {
    transaction("back", false);
    transaction("back-seed", false);
}

#[test]
fn refused_first_paired_colour_restores_the_document_scheme() {
    transaction("paired-rename", true);
    transaction("paired-rename/irreversible", true);
}

#[test]
fn ordering_reload_before_accept_restores_the_saved_edit() {
    transaction("order-departure", false);
}

#[test]
fn ordering_lost_accept_reply_restores_the_saved_edit() {
    transaction("order-ack", false);
}

#[test]
fn ordering_accept_throw_restores_the_saved_edit() {
    transaction("order-accept-throw", false);
}

#[test]
fn ordering_same_document_back_refuses_a_mismatched_edit_frame() {
    transaction("order-back", false);
}

#[test]
fn ordering_failed_refusal_reload_is_retried_before_the_next_read() {
    transaction("order-refuse-retry", false);
}

#[test]
fn ordering_failed_replay_handoff_preserves_the_incumbent_checkpoint() {
    transaction("order-replay", false);
    transaction("order-replay/before-handoff", false);
}

#[test]
fn ordering_a_dead_staging_file_does_not_block_the_next_writer() {
    transaction("order-stage", false);
}

#[test]
fn ordering_malformed_offer_reply_refuses_the_painted_candidate() {
    transaction("order-malformed", false);
}

#[test]
fn ordering_selection_refuses_a_mismatched_frame() {
    transaction("order-selection", false);
}

#[test]
fn ordering_accept_pipe_closure_recovers_using_a_restarted_helper() {
    transaction("order-accept-eof", false);
}

#[test]
fn ordering_back_before_accept_reloads_the_accepted_url() {
    transaction("order-accept-back", false);
}

#[test]
fn seeded_ordinary_edits_bound_the_session_and_browser_exchanges() {
    for retained in ["count-8", "count-64"] {
        transaction(retained, false);
        transaction(retained, true);
    }
    transaction("count-64/extra-browser-read", false);
}
