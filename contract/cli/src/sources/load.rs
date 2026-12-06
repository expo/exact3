//! Loading the file a `use` or a `members` line resolved to.

use super::{contract_text, digest, name_error, Loader, Unit};
use crate::resolve::Resolved;
use crate::CompileError;
use contract_syntax::Span;

impl Loader<'_> {
    /// The unit of the file `resolved` names, loaded and linked unless an
    /// earlier line loaded it. `described` is the line as a refusal names
    /// it, and `span` where it is written.
    pub(super) fn load_resolved(
        &mut self,
        resolved: Resolved,
        described: &str,
        span: Span,
    ) -> Result<usize, Vec<CompileError>> {
        let key = resolved.key;
        if self.active.contains(&key) {
            return Err(vec![name_error(
                "contract-use-cycle",
                format!("{described} returns to a file already being loaded"),
                span,
            )]);
        }
        if let Some(&used) = self.cache.get(&key) {
            return Ok(used);
        }
        let used_src = match resolved.builtin {
            Some(text) => text.to_owned(),
            None => contract_text(&key)
                .map_or_else(|| std::fs::read_to_string(&key), Ok)
                .map_err(|e| {
                    let public = super::home(&key, &resolved.origin, self.app_root)
                        .filter(|name| crate::map::public_path(name));
                    let source = public.as_deref().unwrap_or("the resolved source");
                    let error = name_error(
                        "contract-use-unreadable",
                        format!("{described}: {source}: {e}"),
                        span,
                    );
                    vec![super::unreadable_target(error, public.clone())]
                })?,
        };
        let used = self.sources.paths.len();
        self.sources.paths.push(key.clone());
        self.sources.origins.push(resolved.origin.clone());
        self.sources.digests.push(digest(&used_src));
        self.sources.texts.push(used_src.as_str().into());
        self.active.push(key.clone());
        let is_declaration = key.file_name().is_some_and(|f| f == "exact.json")
            || matches!(resolved.origin, crate::resolve::Origin::Pinned(_));
        if is_declaration {
            // A package's module declaration (LLP 1133.001), whose
            // `use`s name its implementations' files.
            let file = crate::declaration::read(
                &key,
                &used_src,
                used as u32,
                &resolved.origin,
                &mut self.sources.consulted,
            )
            .map_err(|(id, message)| {
                let message = public_declaration(message, &key, &resolved.origin, self.app_root);
                vec![name_error(id, format!("{described}: {message}"), span)]
            })?;
            // One package declares a member of a name (LLP 1133.014 D10 item 1).
            let member = |m: &contract_syntax::ModuleDecl| {
                let sub: serde_json::Value =
                    serde_json::from_str(&m.substitute).unwrap_or_default();
                Some((sub["memberOf"].as_str()?.to_owned(), m.declared.clone()))
            };
            for m in &file.modules {
                let Some(ours) = member(m) else { continue };
                let twice = (self.units.iter().flat_map(|u| &u.file.modules))
                    .find(|o| o.package != m.package && member(o).as_ref() == Some(&ours));
                if let Some(other) = twice {
                    return Err(vec![name_error(
                        "module-member-twice",
                        format!(
                            "{described}: `{}` on `{}` is declared by both {} and {}; an app binds one",
                            ours.1, ours.0, other.package, m.package
                        ),
                        span,
                    )]);
                }
            }
            self.units.push(Unit {
                file,
                targets: Vec::new(),
                parts: Vec::new(),
            });
            self.link(&key, used)?;
        } else {
            self.load_source(&key, &used_src, used as u32)?;
        }
        self.active.pop();
        self.cache.insert(key, used);
        Ok(used)
    }
}

/// A declaration's refusal, naming its files by public paths: a linked package's directory is
/// where this machine keeps it, and the refusal is reported against the importing file.
fn public_declaration(
    message: String,
    key: &std::path::Path,
    origin: &crate::resolve::Origin,
    app_root: &std::path::Path,
) -> String {
    let (dir, public) = match origin {
        crate::resolve::Origin::Package { name, root, .. } => (root.as_path(), name.clone()),
        _ => (
            key,
            super::home(key, origin, app_root)
                .filter(|name| crate::map::public_path(name))
                .unwrap_or_else(|| "the module declaration".into()),
        ),
    };
    message.replace(dir.to_string_lossy().as_ref(), &public)
}
