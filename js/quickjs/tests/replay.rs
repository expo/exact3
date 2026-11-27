use exact_js_quickjs::Realm;
use exact_js_vm_api::*;
use std::{fs, process::Command};

const MODULE: &str = r#"
let total=0;
export async function turn(x) {
    const input = await hostCall(7,x);
    for(let i=0;i<25000;i++) total=(total+input+i)%65521;
    const map=new Map(), a={}, b={};
    map.set(a,'a'); map.set(b,'b'); map.set(a,'first');
    const keys=Object.keys({z:1,12:2,3:3,a:4}).join(',');
    const date=new Date(), local=new Date(2000,0,1);
    return [total,Math.random(),Date.now(),date.toString(),Date(),date.getTimezoneOffset(),
            local.toISOString(),Date.parse('2000-01-01T00:00:00'),date.toLocaleString(),
            Array.from(map.values()).join(','),keys,typeof globalThis["In"+"tl"],typeof globalThis["perfor"+"mance"],
            typeof globalThis["Weak"+"Ref"],typeof globalThis["Shared"+"ArrayBuffer"]].join('|');
}
"#;

#[derive(Default)]
struct Door(Option<(RequestId, u32, Vec<HostArg>)>);
impl Host for Door {
    fn post(&mut self, id: RequestId, op: u32, args: Vec<HostArg>) {
        assert!(self.0.replace((id, op, args)).is_none());
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err(format!("unexpected sync operation {op}"))
    }
}
#[test]
#[ignore = "launched by the fresh-process replay test"]
fn replay_child() {
    let (mode, path) = (
        std::env::var("EXACT_JS_REPLAY_MODE").unwrap(),
        std::env::var_os("EXACT_JS_REPLAY_PATH").unwrap(),
    );
    let recording = mode == "record";
    let inputs = SessionInputs {
        clock_ms: 1_700_000_000_000,
        random_seed: [91; 32],
        locale: "en".into(),
        time_zone: "UTC+05:30".into(),
    };
    let mut r = Realm::new(Limits::default(), inputs);
    r.load(Realm::verify_bytecode(MODULE.as_bytes()).unwrap())
        .unwrap();
    let mut h = Door::default();
    let mut log = String::new();
    let entries = if recording {
        (0..16).map(|i| (i, 2 * i + 15)).collect::<Vec<_>>()
    } else {
        fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| {
                let (a, b) = line.split_once(',').unwrap();
                (a.parse().unwrap(), b.parse().unwrap())
            })
            .collect()
    };
    for (x, input) in entries {
        let out = r.start_call(
            "turn",
            &[Value::Number(f64::from(x))],
            &[Shape::Number],
            &Shape::String,
            &mut h,
        );
        let CallOutcome::Pending(call) = out else {
            panic!("{out:?}")
        };
        let (id, op, args) = h.0.take().unwrap();
        assert_eq!((op, args), (7, vec![HostArg::Number(f64::from(x))]));
        let turn = r.deliver(
            r.generation(),
            id,
            Completion::Ok(HostValue::Number(f64::from(input))),
            &mut h,
        );
        assert!(turn.failed.is_none() && turn.posted.is_empty() && h.0.is_none());
        let [(settled, Ok(value))] = turn.settled.as_slice() else {
            panic!("{turn:?}")
        };
        assert_eq!(*settled, call);
        assert!(value.text().contains("|1700000000000|"));
        assert!(value.text().contains("GMT+0530"));
        assert!(value
            .text()
            .contains("|-330|1999-12-31T18:30:00.000Z|946665000000|"));
        assert!(value
            .text()
            .ends_with("|first,b|3,12,z,a|undefined|undefined|undefined|undefined"));
        println!("REPLAY {} {}", value.text(), r.fuel_spent());
        log.push_str(&format!("{x},{input}\n"));
    }
    assert!(r.fuel_spent() > 0);
    if recording {
        fs::write(path, log).unwrap();
    }
}

#[test]
fn recorded_host_inputs_replay_in_fresh_processes() {
    let path = std::env::temp_dir().join(format!("exact-quickjs-replay-{}", std::process::id()));
    let exe = std::env::current_exe().unwrap();
    let run = |mode, tz, locale| {
        let output = Command::new(&exe)
            .args(["--exact", "replay_child", "--ignored", "--nocapture"])
            .env("EXACT_JS_REPLAY_MODE", mode)
            .env("EXACT_JS_REPLAY_PATH", &path)
            .env("TZ", tz)
            .env("LC_ALL", locale)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("REPLAY "))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let original = run("record", "Pacific/Honolulu", "C");
    let replay = run("replay", "Asia/Tokyo", "C.UTF-8");
    let again = run("replay", "Europe/Berlin", "C");
    let trace = fs::read_to_string(&path).unwrap();
    assert_eq!(trace.lines().count(), 16);
    let seed = trace.replacen("0,15\n", "0,16\n", 1);
    assert_ne!(trace, seed);
    fs::write(&path, seed).unwrap();
    let wrong = run("replay", "Asia/Tokyo", "C.UTF-8");
    fs::remove_file(path).unwrap();
    assert_eq!(original.len(), 16);
    assert_eq!(original, replay);
    assert_eq!(original, again);
    assert_ne!(original, wrong);
}
