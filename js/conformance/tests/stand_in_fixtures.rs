#![forbid(unsafe_code)]
use exact_js_bridge::Bridge;
use exact_js_conformance::{module, LocalHost};
use exact_js_syntax::Mode;
use exact_js_vm_api::*;

fn rec(fields: &[(&str, Shape)]) -> Shape {
    Shape::Record(
        fields
            .iter()
            .map(|(k, s)| (k.to_string(), s.clone()))
            .collect(),
    )
}
fn list(s: Shape) -> Shape {
    Shape::List(Box::new(s))
}
#[test]
fn seeded_stand_in_schema_validator_paths() {
    let src = r#"
        type Issue = {path:string,code:string};
        function issues(rows:any[]):Issue[] {
          let out:Issue[]=[];
          for(let i=0;i<rows.length;i++){
            const r=rows[i], path='rows['+i+']';
            if(typeof r.name!=='string')out.push({path:path+'.name',code:'string'});
            if(r.kind!=='local' && r.kind!=='express')out.push({path:path+'.kind',code:'enum'});
            if(!Array.isArray(r.stops)){out.push({path:path+'.stops',code:'array'});continue}
            for(let j=0;j<r.stops.length;j++){
              if(typeof r.stops[j].minute!=='number')out.push({path:path+'.stops['+j+'].minute',code:'number'});
            }
          }
          return out;
        }
        export function main(){
          let fallback=false;
          try {new Function('return 1')} catch(e){fallback=e instanceof EvalError}
          const rows=[];
          for(let i=0;i<128;i++)rows.push({name:'Station',kind:i%2?'local':'express',stops:[{minute:i}]});
          if(!fallback || issues(rows).length!==0)throw new Error('validator setup');
          rows[3].kind='unknown';rows[90].stops[0].minute='late';rows[123].name=12;rows[127].stops=null;
          return issues(rows)
        }"#;
    let mut r = module(src, Mode::TypeScript, Default::default()).unwrap();
    let issue = rec(&[("path", Shape::String), ("code", Shape::String)]);
    let expected = Value::list(
        [
            ("rows[3].kind", "enum"),
            ("rows[90].stops[0].minute", "number"),
            ("rows[123].name", "string"),
            ("rows[127].stops", "array"),
        ]
        .map(|(p, c)| Value::record(vec![Value::str(p), Value::str(c)]))
        .to_vec(),
    );
    assert_eq!(
        r.start_call("main", &[], &[], &list(issue), &mut LocalHost),
        CallOutcome::Settled(Ok(expected))
    );
}
#[test]
fn seeded_stand_in_effect_registry_pipeline_and_scope() {
    let src = r#"
        type Fault={tag:string,cause:number};
        function registry(){return globalThis[Symbol.for("effect/GlobalValue")]??=new Map()}
        export function main(){
          let r=registry(),scope=new Set(),order='';
          const token={};r.set(token,scope);scope.add(token);
          queueMicrotask(()=>{order+='a'});
          return Promise.resolve(7).then(n=>{order+='b';const f:Fault={tag:'Failed',cause:n};throw f})
            .catch(e=>{if(e.tag!=='Failed')throw e;return e.cause*6})
            .finally(()=>{order+='c';scope.delete(token);r.delete(token)})
            .then(n=>registry()===r && n===42 && order==='abc' && r.size===0 && scope.size===0)
        }"#;
    let mut r = module(src, Mode::TypeScript, Default::default()).unwrap();
    for _ in 0..2 {
        assert_eq!(
            r.start_call("main", &[], &[], &Shape::Bool, &mut LocalHost),
            CallOutcome::Settled(Ok(Value::Bool(true)))
        );
    }
}
#[test]
fn seeded_stand_in_caltrain_station_departures() {
    let src = r#"
        type Station={name:string,minute:number,north:boolean};
        export function main(rows:Station[]){const upcoming=rows.filter(s=>s.north && s.minute>=600)
          .sort((a,b)=>a.minute-b.minute);return {first:upcoming[0].name,departures:upcoming.map(s=>s.minute)} }"#;
    let sh = list(rec(&[
        ("name", Shape::String),
        ("minute", Shape::Number),
        ("north", Shape::Bool),
    ]));
    let answer = rec(&[
        ("first", Shape::String),
        ("departures", list(Shape::Number)),
    ]);
    let data = Value::list(
        [
            ("San Jose", 640, true),
            ("Palo Alto", 590, true),
            ("Millbrae", 610, true),
            ("Belmont", 600, false),
        ]
        .map(|(s, m, n)| {
            Value::record(vec![Value::str(s), Value::Number(m as f64), Value::Bool(n)])
        })
        .to_vec(),
    );
    let mut r = module(src, Mode::TypeScript, Default::default()).unwrap();
    Bridge::register_shape(&mut r, &sh).unwrap();
    Bridge::register_shape(&mut r, &answer).unwrap();
    assert_eq!(
        r.start_call("main", &[data], &[sh], &answer, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::record(vec![
            Value::str("Millbrae"),
            Value::list(vec![Value::Number(610.), Value::Number(640.)])
        ])))
    );
}
