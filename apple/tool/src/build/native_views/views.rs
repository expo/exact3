//! A view's typed surface is compiled in its provider target. The host owns
//! decoding and dispatch so providers never have to parse a props dictionary.
use super::calls::{encode, input};
use exact_module_schema::{
    codegen::{pascal_slug, swift_type},
    FieldDecl, ModuleSchema, TypeRef,
};
use std::fmt::Write;

fn raw_string(ty: &TypeRef) -> bool {
    match ty {
        TypeRef::String { .. } | TypeRef::Bytes { .. } => true,
        TypeRef::Option { inner } => raw_string(inner),
        _ => false,
    }
}

fn fields(name: &str, props: &[FieldDecl], out: &mut String) {
    writeln!(out, "  struct {name}: Decodable {{").unwrap();
    for field in props {
        writeln!(
            out,
            "    let {}: {}",
            field.name,
            swift_type(&field.ty, field.optional)
        )
        .unwrap();
    }
    out.push_str("  }\n");
}

pub(super) fn emit(schema: &ModuleSchema, module: &str, stem: &str, out: &mut String) {
    for view in &schema.views {
        let class = format!("{module}_{}", pascal_slug(&view.name));
        writeln!(out,r#"
@MainActor class {class}: ExactNativeInstance {{
  static let tag = {:?}
  static func factory(_ make: @escaping ({stem}Module, ExactNativeEvents) -> {class}) -> ExactNativeFactory {{
    ExactNativeFactory(for: {stem}Module.self, firstFrame: true) {{ module, props, events in
      let instance = make(module,events)
      do {{
        try instance.setProps(props)
        return instance
      }} catch {{
        instance.destroy()
        throw error
      }}
    }}
  }}"#,view.name).unwrap();

        fields("Props", &view.props, out);
        let keys = view
            .props
            .iter()
            .filter(|f| !raw_string(&f.ty))
            .map(|f| format!("{:?}", f.name))
            .collect::<Vec<_>>()
            .join(", ");
        let props = input(schema, &view.props);
        writeln!(
            out,
            r#"  func update(_ props: Props) throws {{}}
  final override func setProps(_ raw: [String: String]) throws {{
    let bytes = try ExactNativeInstance.encodeProps(raw, structured: [{keys}])
    try update(JSONDecoder().decode(Props.self, from: {props}))
  }}"#
        )
        .unwrap();

        for event in &view.events {
            let name = &event.name;
            let method = format!("emit{}", pascal_slug(name));
            if event.payload == TypeRef::Unit {
                writeln!(
                    out,
                    "  func {method}() throws {{ try events.event({name:?}) }}"
                )
                .unwrap();
            } else {
                let ty = swift_type(&event.payload, false);
                let body = encode(schema, &event.payload);
                writeln!(out,"  func {method}(_ result: {ty}) throws {{ try events.event({name:?}, encoded: {body}) }}").unwrap();
            }
        }
        if !view.commands.is_empty() {
            out.push_str("  enum Command {\n");
            for command in &view.commands {
                let mut case = command.name.clone();
                if !command.args.is_empty() {
                    let params = command
                        .args
                        .iter()
                        .map(|f| format!("{}: {}", f.name, swift_type(&f.ty, f.optional)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    write!(case, "({params})").unwrap();
                }
                writeln!(out, "    case {case}").unwrap();
            }
            out.push_str(
                r#"  }
  func perform(_ command: Command) throws {
    throw ModuleCallError.declaredRefusal(reason: "Unhandled command")
  }
  final override func command(_ name: String, args: [String: Any]) throws {
    switch name {
"#,
            );
            for command in &view.commands {
                let name = &command.name;
                writeln!(out, "    case {name:?}:").unwrap();
                if command.args.is_empty() {
                    writeln!(out, "      try perform(.{name})").unwrap();
                } else {
                    let args = format!("{}Args", pascal_slug(name));
                    fields(&args, &command.args, out);
                    let body = input(schema, &command.args);
                    let values = command
                        .args
                        .iter()
                        .map(|f| format!("{}: value.{}", f.name, f.name))
                        .collect::<Vec<_>>()
                        .join(", ");
                    writeln!(
                        out,
                        r#"      let bytes = try JSONSerialization.data(withJSONObject: args)
      let value = try JSONDecoder().decode({args}.self, from: {body})
      try perform(.{name}({values}))"#
                    )
                    .unwrap();
                }
            }
            out.push_str(
                "    default: throw ModuleCallError.declaredRefusal(reason: name)\n    }\n  }\n",
            );
        }
        out.push_str("}\n");
    }
}
