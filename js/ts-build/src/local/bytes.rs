//! The plan's portable wire type for bytes is a padded standard base64
//! string. Generate conversions only at fields whose declared type needs one.

use exact_module_schema::{FieldDecl, ModuleSchema, TypeRef};
use std::collections::BTreeSet;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Conversions {
    shapes: BTreeSet<String>,
    needed: bool,
}

impl Conversions {
    pub(super) fn new(schema: &ModuleSchema) -> Self {
        let mut codec = Self::default();
        loop {
            let count = codec.shapes.len();
            for s in &schema.shapes {
                if s.fields.iter().any(|f| codec.converts(&f.ty)) {
                    codec.shapes.insert(s.name.clone());
                }
            }
            if count == codec.shapes.len() {
                return codec;
            }
        }
    }
    fn converts(&self, t: &TypeRef) -> bool {
        match t {
            TypeRef::Bytes { .. } => true,
            TypeRef::Option { inner } => self.converts(inner),
            TypeRef::List { item, .. } => self.converts(item),
            TypeRef::Named { name } => self.shapes.contains(name),
            _ => false,
        }
    }

    pub(super) fn emit(&self, schema: &ModuleSchema, text: &mut String) {
        if !self.needed {
            return;
        }
        text.push_str(CODEC);
        for shape in schema
            .shapes
            .iter()
            .filter(|s| self.shapes.contains(&s.name))
        {
            for direction in ["encode", "decode"] {
                let body = self.record(&shape.fields, "v", direction);
                writeln!(
                    text,
                    "function ${direction}Shape{}(v:any):any {{ return {body}; }}",
                    shape.name
                )
                .unwrap();
            }
        }
    }

    pub(super) fn args(&mut self, args: &[FieldDecl]) -> String {
        if args.is_empty() {
            return "{}".to_owned();
        }
        if !args.iter().any(|f| self.converts(&f.ty)) {
            return "options".to_owned();
        }
        self.needed = true;
        self.record(args, "options", "encode")
    }

    pub(super) fn reply(&mut self, t: &TypeRef, call: String) -> String {
        if !self.converts(t) {
            return call;
        }
        self.needed = true;
        let value = self.expression(t, "value", "decode");
        format!("{call}.then((value:any)=>({value}))")
    }

    fn record(&self, fields: &[FieldDecl], value: &str, dir: &str) -> String {
        let members = fields
            .iter()
            .filter(|f| self.converts(&f.ty))
            .map(|f| {
                let field = &f.name;
                let v = self.expression(&f.ty, &format!("{value}.{field}"), dir);
                format!("{field}:{v}")
            })
            .collect::<Vec<_>>()
            .join(",");
        format!("{{...{value},{members}}}")
    }

    fn expression(&self, t: &TypeRef, v: &str, dir: &str) -> String {
        match t {
            TypeRef::Bytes { .. } => format!("${dir}Bytes({v})"),
            TypeRef::Option { inner } => {
                format!("{v}==null?null:{}", self.expression(inner, v, dir))
            }
            TypeRef::List { item, .. } => format!(
                "{v}.map((item:any)=>({}))",
                self.expression(item, "item", dir)
            ),
            TypeRef::Named { name } => format!("${dir}Shape{name}({v})"),
            _ => v.to_owned(),
        }
    }
}

const CODEC: &str = r#"
const $alphabet="ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
function $encodeBytes(bytes:Uint8Array):string {
    if (!(bytes instanceof Uint8Array)) throw new TypeError("expected Uint8Array");
    let value=0,bits=0;
    const chars:string[]=[];
    for(const b of bytes) {
        value=(value<<8)|b;
        bits+=8;
        while(bits>=6) {
            bits-=6;
            chars.push($alphabet.charAt((value>>>bits)&63));
        }
    }
    if(bits) chars.push($alphabet.charAt((value<<(6-bits))&63));
    while(chars.length%4) chars.push("=");
    return chars.join("");
}
function $decodeBytes(text:string):Uint8Array {
    if (typeof text!=="string" || text.length%4) throw new TypeError("invalid base64");
    const bytes:number[]=[];
    let value=0,bits=0;
    for (const c of text) {
        if (c==="=") break;
        const n=$alphabet.indexOf(c);
        if (n<0) throw new TypeError("invalid base64");
        value=(value<<6)|n;
        bits+=6;
        if(bits>=8) {
            bits-=8;
            bytes.push((value>>>bits)&255);
        }
    }
    const result=new Uint8Array(bytes);
    if ($encodeBytes(result)!==text) throw new TypeError("invalid base64");
    return result;
}
"#;
