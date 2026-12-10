use super::*;
#[test]
fn seeded_retained_decode_hooks_require_one_anchor() {
    let compiled=contract::compile("type Row = {\n  price: string,\n}\nsource load() -> Row[]:\n  url \"https://numbers.example/rows\"\ncomponent App:\n  resource rows = load() as shape Row[] else empty()\n  view:\n    text `${rows.length}`\n").unwrap();
    let plan = Plan::new(&compiled);
    crate::expr::Helper::Parsed.require(&plan);
    for (source, transaction) in [
        (include_str!("mutation.js"), true),
        (include_str!("resource.js"), false),
    ] {
        assert!(wire(&plan, source.into(), transaction).is_ok());
        let from = if transaction {
            "return {value:row.decode(parsed)};"
        } else {
            "value=resource.decode(parsed)"
        };
        for to in [String::new(), from.repeat(2)] {
            assert!(wire(&plan, source.replace(from, &to), transaction).is_err());
        }
    }
}

#[test]
#[ignore = "hourly: parsed record fields follow decoded changes without retaining retired rows"]
fn parsed_record_fields_follow_decoded_changes_without_retaining_retired_rows() {
    let parse = crate::expr::Helper::Number.source();
    let parse = crate::turn_work::number(parse).unwrap();
    for n in [0, 64, 256, 1024] {
        let helpers = format!(
            "{}{}",
            include_str!("number-rows.js"),
            include_str!("number-retain.js")
        );
        let check = |helpers: &str| {
            let source=format!("const $work={{parses:0}};{parse}{helpers}let old=Array.from({{length:{n}}},(_,i)=>[i,i+'.50']);for(const r of old){{$parsed(r,1);$parsed(r,1);}}if($work.parses!=={n})process.exit(1);const next=$retain(old,[...old.map(r=>[...r]),[{n},'{n}.50']]);$work.parses=0;for(const r of next){{$parsed(r,1);$parsed(r,1);}}if($work.parses!==1||next.slice(0,{n}).some((r,i)=>r!==old[i]))process.exit(2);let row=[0,'not a number'];if($parsed(row,1)!==null||$parsed(row,1)!==null)process.exit(3);row[1]='2.50';if($parsed(row,1)!==2.5)process.exit(4);const changed=$retain(next,next.map((r,i)=>i===0?[r[0],'900.25']:[...r]));if($parsed(changed[0],1)!==900.25)process.exit(5);");
            std::process::Command::new("bun")
                .args(["-e", &source])
                .status()
                .unwrap()
                .success()
        };
        assert!(check(&helpers));
        assert!(!check(&helpers.replace(
            "if(old&&old[0]===input)",
            "if(false&&old&&old[0]===input)"
        )));
        assert!(!check(
            &helpers.replace("if(old&&old[0]===input)", "if(old)")
        ));
    }
}
