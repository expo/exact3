//! Declared substitutes on the JS target, from the compiled third-party
//! interface (LLP 1133.030 D12).
use serde_json::{json, Value as Json};

const EPOCH: u64 = 1_800_000_000_000;
const EXTRA: &str = r#"  state heard = 0
  action heardChime(tag: string)
    heard = heard + 1
  state timerOn = false
  action arm
    timerOn = true
  task pauseOnSeek when timerOn
    after(500, hold)
  view
"#;

fn plan() -> exact_plan::Plan {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join(format!(
        "target/module-substitute-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let package = dir.join("node_modules/@fixture/chime");
    std::fs::create_dir_all(&package).unwrap();
    let fixture = root.join("contract/cli/tests/chime");
    let mut interface: Json =
        serde_json::from_slice(&std::fs::read(fixture.join("exact.json")).unwrap()).unwrap();
    interface["permission"][0]["requires"] = json!({"web": ["ping"]});
    for name in interface["names"].as_array_mut().unwrap() {
        name["substitute"]
            .as_object_mut()
            .unwrap()
            .remove("unsupported");
        if name["source"] == "chimeStatus" {
            name["substitute"]["targets"]["web"] =
                json!({"android": {"exact": false, "ping": "prompt"}});
        }
        if name["send"] == "setChime" {
            name["substitute"]["list"]["tap"]["choices"]["ack"] =
                json!({"event": "chimeclick", "args": ["tag"]});
        }
    }
    interface["names"].as_array_mut().unwrap().push(
        json!({"event": "chimeclick", "on": "root", "raised": "activation", "args": ["string"], "hold": 4}),
    );
    std::fs::write(package.join("exact.json"), interface.to_string()).unwrap();
    std::fs::copy(fixture.join("package.json"), package.join("package.json")).unwrap();
    let source = std::fs::read_to_string(fixture.join("app/app.contract")).unwrap();
    let source = source
        .replace("use chimeStatus,", "use chimeclick, chimeStatus,")
        .replace("  view\n", EXTRA)
        .replace("    column\n", "    column chimeclick=heardChime\n");
    std::fs::write(dir.join("app.contract"), source).unwrap();
    let plan = contract::compile_path_all(&dir.join("app.contract"), false)
        .unwrap_or_else(|e| panic!("{e:?}"))
        .0;
    std::fs::remove_dir_all(dir).unwrap();
    plan
}

fn call(send: &str, args: Json) -> Json {
    json!({"call": {"extension": "chime", "send": send, "args": args}})
}

fn schedule(args: Json) -> Json {
    let mut fields =
        json!({"tag": "t", "title": "Tea", "at": null, "duration": null, "snooze": 30000});
    fields
        .as_object_mut()
        .unwrap()
        .extend(args.as_object().unwrap().clone());
    call("setChime", fields)
}

fn prefer(name: &str, state: &str) -> Json {
    json!({"prefer": {"permission": {name: state}}})
}

fn js(plan: &exact_plan::Plan, steps: &[Json]) -> Vec<Json> {
    let mut rows = serde_json::Map::new();
    for m in &plan.modules {
        let source = &plan.sources[m.source.0 as usize];
        let options: Json = if source.params.len == 0 {
            Json::Null
        } else {
            serde_json::from_str(&crate::emit::surface_type_json(
                plan,
                plan.source_params[source.params.start as usize].ty,
            ))
            .unwrap()
        };
        rows.insert(
            plan.str(source.name).into(),
            json!([
                format!("{}.{}", plan.str(m.extension), plan.str(m.declared)),
                m.send,
                serde_json::from_str::<Json>(plan.str(m.substitute)).unwrap(),
                serde_json::from_str::<Json>(&crate::emit::surface_type_json(plan, source.ty))
                    .unwrap(),
                plan.str(m.request),
                options,
                m.live,
            ]),
        );
    }
    let script = format!(
        "const rows={}; const steps={}; const epoch={EPOCH};\n{DRIVE}",
        Json::Object(rows),
        json!(steps)
    );
    let out = std::process::Command::new(std::env::var_os("BUN").unwrap_or_else(|| "bun".into()))
        .args(["-e", &script])
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

const DRIVE: &str = r#"
import {mock} from 'bun:test';
mock.module('./host/web-js/navigation.js', () => import('./host/web/navigation.js'));
for (const n of ['prompt-glue', 'alert-message', 'menu-rows']) mock.module(`./host/web-js/${n}.js`, () => ({}));
mock.module('./host/web-js/wakelock-glue.js', () => ({displayed: () => true}));
mock.module('./host/web-js/names.js', () => ({sourceTypes: {}}));
globalThis.location = new URL(`http://fixture.invalid/?agent&epoch=${epoch}`);
const {modules} = await import('./host/web-js/modules.js');
const rt = await import('./host/web-js/rt.js');
rt.clock.agent = true;
rt.data.grants = 'device.alarms timer';
let heard = 0;
modules(rows, {}, {}, {'chime.chimeclick': [() => () => { heard++; }, 'activation', 4, ['s'], 'heardChime']});
const ext = exact.extensions, replies = [], out = [];
for (const step of steps) {
  if (step.arm) rt.every(500, () => { rt.Hosts.holdChime('app', ['t']); return true; }, true, 'pauseOnSeek');
  if (step.call) ext.call(step.call).then(v => replies.push(v));
  if (step.prefer) { const v = ext.prefer(step.prefer); if (v.error) throw Error(v.error); }
  if (step.clock != null) rt.advance(step.clock);
  if (step.answer) { const v = ext.answer({op:'tap', ticket:ext.holds()[0].ticket, choice:step.answer}); if (v.error) throw Error(v.error); }
  if (step.choice) { const v = ext.answer({op:'tap', ticket:ext.declared().chimes[0].ref, choice:step.choice}); if (v.error) throw Error(v.error); }
  await Promise.resolve();
  const entries = ext.declared().chimes.map(({ref, ...e}) => e);
  out.push({entries, permissions:ext.state().chime.permissions, held:ext.holds().map(h=>h.device.args.capability),
    status:await ext.call({extension:'chime',source:'chimeStatus'}),
    listed:await ext.call({extension:'chime',source:'chimes'}), replies:[...replies], heard});
}
console.log(JSON.stringify(out));
"#;

#[test]
fn declared_substitute_permissions_behave_deterministically() {
    let plan = plan();
    let steps = vec![
        schedule(json!({"duration": 60000})),
        json!({"answer": "allow"}),
        json!({"answer": "deny"}),
        prefer("chime", "prompt"),
        call("requestChime", json!({})),
        json!({"answer": "deny"}),
        prefer("chime", "granted"),
        prefer("ping", "denied"),
        schedule(json!({"duration": 60000})),
        prefer("ping", "prompt"),
        schedule(json!({"duration": 60000})),
        json!({"answer": "cancel"}),
        call("requestChime", json!({})),
        json!({"answer": "allow"}),
    ];
    let trace = js(&plan, &steps);
    assert_eq!(trace.len(), steps.len());
    assert_eq!(trace[0]["held"], json!(["ping"]));
    assert_eq!(trace[1]["held"], json!(["chime"]));
    assert_eq!(trace[2]["permissions"]["chime"], json!("denied"));
    assert_eq!(trace[5]["permissions"]["chime"], json!("denied"));
    assert_eq!(trace[13]["permissions"]["chime"], json!("granted"));
}

#[test]
fn declared_substitute_due_times_and_updates_behave_deterministically() {
    let plan = plan();
    let steps = vec![
        prefer("chime", "granted"),
        prefer("ping", "granted"),
        schedule(json!({"at": EPOCH - 1})),
        schedule(json!({"at": EPOCH})),
        schedule(json!({"at": EPOCH + 1})),
        json!({"clock": 1}),
        json!({"clock": 2}),
        json!({"choice": "ack"}),
        json!({"choice": "snooze"}),
        json!({"clock": 10002}),
        call("holdChime", json!({"tag":"t"})),
        json!({"clock": 100000}),
        call("holdChime", json!({"tag":"t"})),
        call("goChime", json!({"tag":"t"})),
        json!({"clock": 120000}),
        json!({"choice": "stop"}),
        call("goChime", json!({"tag":"t"})),
        schedule(json!({"at": EPOCH + 120000})),
        schedule(json!({"at": EPOCH + 119999})),
        schedule(json!({"duration": 60000})),
        schedule(json!({"duration": 1000})),
        json!({"clock": 121000}),
        call("stopChime", json!({"tag":"t"})),
    ];
    let trace = js(&plan, &steps);
    assert_eq!(trace.len(), steps.len());
    assert_eq!(trace[7]["heard"], json!(1));
    assert_eq!(trace.last().unwrap()["entries"], json!([]));

    let seek = js(
        &plan,
        &[
            prefer("chime", "granted"),
            prefer("ping", "granted"),
            schedule(json!({"duration": 1000})),
            json!({"arm": true}),
            json!({"clock": 1000}),
        ],
    );
    assert_eq!(seek.len(), 5);
}

#[test]
fn declared_list_identity_respects_session_and_app_scope() {
    for scope in ["session", "app"] {
        let mut plan = plan();
        let second = exact_plan::StrId(plan.strings.len() as u32);
        plan.strings.push("second");
        let i = plan
            .modules
            .iter()
            .position(|m| plan.str(m.declared) == "stopChime")
            .unwrap();
        plan.modules[i].extension = second;
        plan.set_module_substitute(
            i,
            &json!({"effect": true, "list": {"state": "chimes", "key": "tag", "scope": scope}})
                .to_string(),
        );
        let row = plan.modules.remove(i);
        plan.modules.push(row);
        let i = plan
            .modules
            .iter()
            .position(|m| plan.str(m.declared) == "setChime")
            .unwrap();
        let mut sub: Json = serde_json::from_str(plan.str(plan.modules[i].substitute)).unwrap();
        sub["list"]["scope"] = json!(scope);
        plan.set_module_substitute(i, &sub.to_string());
        let trace = js(
            &plan,
            &[
                prefer("chime", "granted"),
                prefer("ping", "granted"),
                schedule(json!({"tag": "a", "duration": 1000})),
                json!({"call": {"extension": "second", "send": "stopChime", "args": {"tag": "b"}}}),
                json!({"call": {"extension": "second", "send": "stopChime", "args": {"tag": "a"}}}),
            ],
        );
        let entries_after_add = trace[2]["entries"].as_array().unwrap();
        let entries_after_other = trace[3]["entries"].as_array().unwrap();
        let entries_after_same = trace[4]["entries"].as_array().unwrap();
        if scope == "session" {
            assert_eq!(entries_after_add.len(), 1);
            assert_eq!(entries_after_other.len(), 2);
            assert_eq!(entries_after_same.len(), 2);
            assert_eq!(entries_after_same[0]["tag"], json!("b"));
            assert_eq!(entries_after_same[1]["tag"], json!("a"));
            assert_eq!(entries_after_same[1]["delivered"], json!(true));
        } else {
            assert_eq!(entries_after_add.len(), 0, "{trace:?}");
        }
    }
}
