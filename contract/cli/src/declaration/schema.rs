//! Compiler input exported from a module schema.

use contract_syntax::{File, Span};
use serde_json::{json, Value};

pub(super) fn read(json: &Value, digest: &str, span: Span, file: &mut File) -> Result<(), String> {
    if json["schemaVersion"] != 1 {
        return Err("module-schema declaration must have `schemaVersion: 1`".into());
    }
    let package = json["name"].as_str().ok_or("declaration missing `name`")?;
    let local = package.starts_with("local/");
    let mut add = |entry: &Value, slice: &str| -> Result<(), String> {
        let mut module = super::module(entry, package, json, span)?;
        if local {
            module.extension = package.to_owned();
        }
        module.request = format!("schema:{slice}:{digest}");
        file.modules.push(module);
        Ok(())
    };
    for op in json["operations"].as_array().into_iter().flatten() {
        let name = op["name"].as_str().ok_or("operation missing `name`")?;
        let slice = op["slice"].as_str().ok_or("operation missing `slice`")?;
        let options = &op["options"];
        let entry = json!({
            "send": name, "options": options, "answers": op["answers"],
            "substitute": { "schemaWire": options, "schemaShapes": json["shapes"] },
        });
        add(&entry, slice)?;
    }
    if local {
        for (view, value) in super::object(&json["views"]) {
            let slice = value["slice"].as_str().ok_or("view missing `slice`")?;
            let tag = exact_module_schema::local::view_tag(package, view);
            for command in value["commands"].as_array().into_iter().flatten() {
                let cmd: exact_module_schema::ViewCommandDecl =
                    serde_json::from_value(command.clone()).map_err(|e| e.to_string())?;
                let mut options = json!({"target": {"type":"string", "wire":{"kind":"string"}, "optional":false}});
                for field in cmd.args {
                    if field.name == "target" {
                        return Err(format!(
                            "`{view}.{}` reserves `target` for the view id",
                            cmd.name
                        ));
                    }
                    let ty =
                        exact_module_schema::export::type_string(&field.ty, &Default::default())?;
                    options[&field.name] =
                        json!({"type": ty, "wire": field.ty, "optional":field.optional});
                }
                let entry = json!({
                    "send": format!("{view}.{}",cmd.name), "options": options, "answers": null,
                    "substitute": {
                        "schemaWire": options, "schemaShapes": json["shapes"],
                        "viewCommand": {"tag": tag, "command": cmd.name, "replay": cmd.replay}
                    }
                });
                add(&entry, slice)?;
            }
        }
        for (group, field) in [("streams", "item"), ("publishedValues", "type")] {
            for (name, export) in super::object(&json[group]) {
                let wire =
                    serde_json::from_value(export[field].clone()).map_err(|e| e.to_string())?;
                let ty = exact_module_schema::export::type_string(&wire, &Default::default())?;
                let slice = export["slice"].as_str().ok_or("source missing `slice`")?;
                let mut descriptor = json!({"schemaWire": {}, "schemaShapes":json["shapes"]});
                if group == "streams" {
                    descriptor["stream"] = export["contract"].clone();
                } else {
                    descriptor["publishedValue"] = true.into();
                }
                let entry = json!({
                    "source": name, "answers": ty, "live": group == "streams",
                    "substitute": descriptor,
                });
                add(&entry, slice)?;
            }
        }
    }
    Ok(())
}
