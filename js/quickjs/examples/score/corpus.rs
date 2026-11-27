use super::*;

#[derive(Default)]
struct Door(Vec<(RequestId, u32, Vec<HostArg>)>);
impl Host for Door {
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
    fn post(&mut self, id: RequestId, op: u32, args: Vec<HostArg>) {
        self.0.push((id, op, args))
    }
}
fn app<R: Candidate>(name: &str, dir: &Path) -> Check<()> {
    let src = fs::read_to_string(dir.join(format!("{name}.mjs"))).map_err(|e| e.to_string())?;
    let mut realm = R::open(R::bake(&src)?)?;
    if name == "letters" {
        return checked(
            &mut realm,
            "countLetters",
            &[Value::str("aaaaaabc")],
            &[Shape::String],
            &Shape::Number,
            &Value::Number(6.),
        );
    }
    let bell = name == "bell";
    let (field, shape, expected) = if bell {
        ("done", Shape::Bool, Value::Bool(true))
    } else {
        ("n", Shape::Number, Value::Number(17.))
    };
    let mut door = Door::default();
    let call = realm.start_call(
        "answer",
        &[
            Value::str(if bell { "quiet" } else { "pull" }),
            Value::list(vec![Value::str("t 1")]),
        ],
        &[Shape::String, Shape::List(Box::new(Shape::String))],
        &Shape::Record(vec![(field.into(), shape)]),
        &mut door,
    );
    let CallOutcome::Pending(id) = call else {
        return Err(format!("expected pending call, got {call:?}"));
    };
    let [(req, op, args)] = door.0.as_slice() else {
        return Err(format!("expected one post, got {}", door.0.len()));
    };
    let arg = if bell {
        "t1"
    } else {
        "__PULL_ORIGIN__/pull?tag=t%201"
    };
    if *op != if bell { 1 } else { 2 } || args.as_slice() != [HostArg::String(arg.into())] {
        return Err(format!("wrong post {op} {args:?}"));
    }
    let reply = if bell {
        HostValue::Undefined
    } else {
        HostValue::String("17".into())
    };
    let turn = realm.deliver(realm.generation(), *req, Completion::Ok(reply), &mut door);
    if turn.failed.is_some()
        || turn.settled != [(id, Ok(Value::record(vec![expected])))]
        || door.0.len() != 1
    {
        return Err(format!("wrong completion {turn:?}"));
    }
    Ok(())
}
pub fn check<R: Candidate>(dir: &Path) -> Check<()> {
    let mut failures = vec![];
    for name in ["letters", "bell", "tide"] {
        match app::<R>(name, dir) {
            Ok(()) => println!("APP {name} pass"),
            Err(e) => {
                println!("APP {name} {e}");
                failures.push(name)
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!("modules refused: {}", failures.join(", ")))
    }
}
