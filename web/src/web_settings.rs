//! Stable keys for the root settings explicitly listed by a standalone web publication.
use super::{slot_decoder, Plan};
use crate::resource::quote;
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, num::NonZeroU32};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    #[serde(default)]
    namespace: String,
    version: NonZeroU32,
    pub(super) slots: BTreeMap<String, Slot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Slot {
    #[serde(default)]
    from: Vec<Legacy>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    key: String,
    #[serde(default)]
    path: Vec<String>,
}

impl Settings {
    pub(super) fn runtime(
        &self,
        plan: &Plan,
        persisted: &[(usize, u32)],
    ) -> Result<String, String> {
        let private = std::cell::OnceCell::new();
        let mut has_imports = false;
        let mut rows = Vec::new();
        for &(index, id) in persisted {
            let slot = &plan.slots[id as usize];
            let name = plan.str(slot.name);
            let decode = slot_decoder(plan, slot.ty)
                .ok_or_else(|| format!("unsupported persisted setting {name}"))?;
            let (key, imports) = match self.slots.get(name) {
                Some(setting) => {
                    has_imports |= !setting.from.is_empty();
                    let imports = setting
                        .from
                        .iter()
                        .map(|source| {
                            let path = source
                                .path
                                .iter()
                                .map(|s| quote(s))
                                .collect::<Vec<_>>()
                                .join(",");
                            format!("[{},[{path}]]", quote(&source.key))
                        })
                        .collect::<Vec<_>>()
                        .join(",");
                    (
                        format!("exact:settings:{}:{}:{name}", self.namespace, self.version),
                        imports,
                    )
                }
                None => {
                    let digest = private.get_or_init(|| crate::web_keep::plan_digest12(plan));
                    (format!("exact:persist:v1:{digest}:{name}"), String::new())
                }
            };
            rows.push(format!("[{index},{},{decode},[{imports}]]", quote(&key)));
        }
        Ok(format!(
            "const PERSIST_SLOTS=[{}];\n{}",
            rows.join(","),
            crate::routes::select_template(include_str!("web-settings.js"), "legacy", has_imports)
        ))
    }

    pub(crate) fn read(manifest: &Value, plan: &Plan) -> Result<Option<Self>, String> {
        let Some(raw) = manifest.get("web_settings") else {
            return Ok(None);
        };
        let mut settings: Self =
            serde_json::from_value(raw.clone()).map_err(|why| format!("web_settings: {why}"))?;
        if raw.get("namespace").is_none() {
            settings.namespace = manifest["app"]["id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
        }
        if settings.namespace.is_empty()
            || !settings
                .namespace
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(
                "web_settings.namespace needs letters, digits, dots, hyphens or underscores".into(),
            );
        }
        if settings.slots.is_empty() {
            return Err("web_settings.slots needs at least one root persisted state".into());
        }
        for (name, slot) in &settings.slots {
            if !plan
                .slots
                .iter()
                .any(|s| s.persist && s.owner.is_none() && plan.str(s.name) == name)
            {
                return Err(format!(
                    "web_settings.slots.{name} must name a root state declared persist"
                ));
            }
            if slot
                .from
                .iter()
                .any(|s| s.key.is_empty() || s.key.starts_with("exact:settings:"))
            {
                return Err(format!("web_settings.slots.{name}.from needs a named legacy key outside the stable settings namespace"));
            }
        }
        Ok(Some(settings))
    }
}
