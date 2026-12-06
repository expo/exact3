//! File-private namespace targets and qualified resolution (`LLP 1217.002` N2–N4).

use super::{Kind, Scope};
use crate::parser::SyntaxError;
use crate::Span;
use std::collections::{HashMap, HashSet};

/// One namespace-imported target file's exported surface and lazy security metadata.
///
/// Stored on [`Scope::namespaces`] behind an `Arc` so `scope::rescope` dereferences
/// target exports directly while keeping namespace aliases strictly file-private
/// (never copied into `Scope::names`).
#[derive(Debug, Clone, Default)]
pub struct NamespaceTarget {
    /// Target file's exported names (its own declarations + `LLP 1091` D3 named re-exports).
    /// Retains `Kind::Decoration` entries solely so `Ns.hl` emits `contract-use-decoration-named`.
    pub names: HashMap<(Kind, String), String>,
    /// Target file's path as diagnostics display it (relative to app root).
    pub shown: String,
    /// The authored import specifier (for actionable `use { ... } from "..."` suggestions).
    pub specifier: String,
    /// Collection names declared in the target file (`contract-use-collection`).
    pub collections: HashSet<String>,
    /// Data-only / bytes-carrying native module members by mangled name:
    /// `(is_bytes, declared_name, package_name)`.
    pub restricted_modules: HashMap<String, (bool, String, String)>,
    /// Unadmitted native module members by local name:
    /// `(error_id, schema_section, package_name)`.
    pub unadmitted: HashMap<String, (&'static str, &'static str, String)>,
    /// Loader unit index of the target file.
    pub target_unit: usize,
}

impl Scope {
    /// Split `name` as `(namespace_alias, member)` when `namespace_alias` is a
    /// declared namespace import in this file.
    pub fn split_qualified<'a>(&self, name: &'a str) -> Option<(&'a str, &'a str)> {
        let (ns, member) = name.split_once('.')?;
        self.namespaces.contains_key(ns).then_some((ns, member))
    }

    /// Read-only lookup across both flat `names` and file-private `namespaces`.
    pub fn lookup(&self, kind: Kind, name: &str) -> Option<&str> {
        if let Some((ns, member)) = self.split_qualified(name) {
            return self
                .namespaces
                .get(ns)?
                .names
                .get(&(kind, member.to_owned()))
                .map(String::as_str);
        }
        self.get(kind, name)
    }

    /// Resolve a namespace-qualified reference `ns.member` for `kind`, recording
    /// alias usage, enforcing lazy per-member security boundaries, and emitting
    /// actionable diagnostics into `self.refused` on failure.
    pub(super) fn resolve_qualified(
        &self,
        kind: Kind,
        ns: &str,
        member: &str,
        span: Span,
    ) -> Result<Option<&str>, SyntaxError> {
        self.used_namespaces.borrow_mut().insert(ns.to_owned());
        let Some(target) = self.namespaces.get(ns) else {
            return Ok(None);
        };
        if let Some(err) = check_member_boundary(target, ns, member, span) {
            self.refused.borrow_mut().push(err);
            return Ok(None);
        }
        if kind == Kind::Decoration {
            self.refused
                .borrow_mut()
                .push(decoration_named_error(target, ns, member, span));
            return Ok(None);
        }
        if let Some(to) = target.names.get(&(kind, member.to_owned())) {
            if let Some((is_bytes, declared, package)) = target.restricted_modules.get(to) {
                self.refused
                    .borrow_mut()
                    .push(restricted_module_error(*is_bytes, declared, package, span));
                return Ok(None);
            }
            return Ok(Some(to.as_str()));
        }
        if target
            .names
            .contains_key(&(Kind::Decoration, member.to_owned()))
        {
            self.refused
                .borrow_mut()
                .push(decoration_named_error(target, ns, member, span));
            return Ok(None);
        }
        self.refused
            .borrow_mut()
            .push(unknown_member_error(target, kind, ns, member, span));
        Ok(None)
    }

    /// Report a qualified name used in a type position that resolved to a `fn` / module
    /// rather than a `shape` or `enum`.
    pub(super) fn push_not_type(&self, ns: &str, member: &str, span: Span) {
        let shown = self
            .namespaces
            .get(ns)
            .map(|t| t.shown.as_str())
            .unwrap_or(ns);
        self.refused.borrow_mut().push(SyntaxError {
            id: "contract-use-unknown-member",
            message: format!(
                "`{ns}.{member}` from `{shown}` is not a shape or enum and cannot be used as a type"
            ),
            span,
        });
    }

    /// Report a qualified name used in `Id<...>` / `parseId<...>` that is not a `shape`.
    pub(super) fn push_not_shape(&self, ns: &str, member: &str, span: Span) {
        let shown = self
            .namespaces
            .get(ns)
            .map(|t| t.shown.as_str())
            .unwrap_or(ns);
        self.refused.borrow_mut().push(SyntaxError {
            id: "contract-use-unknown-member",
            message: format!(
                "`{ns}.{member}` from `{shown}` is not a shape; `Id<T>` and `parseId<T>` expect a shape"
            ),
            span,
        });
    }

    /// Report a qualified name used as an enum qualifier or variant constructor that is not an `enum`.
    pub(super) fn push_not_enum(&self, ns: &str, member: &str, span: Span) {
        let shown = self
            .namespaces
            .get(ns)
            .map(|t| t.shown.as_str())
            .unwrap_or(ns);
        self.refused.borrow_mut().push(SyntaxError {
            id: "contract-use-unknown-member",
            message: format!("`{ns}.{member}` from `{shown}` is not an enum"),
            span,
        });
    }

    /// Report a qualified enum called as `Ns.Enum(...)` instead of `Ns.Enum.Variant(...)`.
    pub(super) fn push_enum_called(&self, ns: &str, member: &str, span: Span) {
        self.refused.borrow_mut().push(SyntaxError {
            id: "contract-use-unknown-member",
            message: format!(
                "`{ns}.{member}` is an enum, not a callable shape or function: write `{ns}.{member}.<Variant>`"
            ),
            span,
        });
    }

    /// Report a stray `Ns.member` expression in value position (e.g. `Helpers.trim`
    /// missing `()`, `Shapes.Status` missing `.Variant`, or an unknown member).
    pub(super) fn push_stray_member(&self, ns: &str, member: &str, span: Span) {
        self.used_namespaces.borrow_mut().insert(ns.to_owned());
        let Some(target) = self.namespaces.get(ns) else {
            return;
        };
        if let Some(err) = check_member_boundary(target, ns, member, span) {
            self.refused.borrow_mut().push(err);
            return;
        }
        if let Some(to) = target.names.get(&(Kind::Call, member.to_owned())) {
            if let Some((is_bytes, declared, package)) = target.restricted_modules.get(to) {
                self.refused
                    .borrow_mut()
                    .push(restricted_module_error(*is_bytes, declared, package, span));
                return;
            }
            if self.enums.contains(to) {
                self.refused.borrow_mut().push(SyntaxError {
                    id: "contract-use-unknown-member",
                    message: format!(
                        "`{ns}.{member}` is an enum from `{}`, not a value: write `{ns}.{member}.<Variant>`",
                        target.shown
                    ),
                    span,
                });
            } else {
                self.refused.borrow_mut().push(SyntaxError {
                    id: "contract-use-unknown-member",
                    message: format!(
                        "`{ns}.{member}` is a shape or function from `{}`: call it as `{ns}.{member}(...)`",
                        target.shown
                    ),
                    span,
                });
            }
            return;
        }
        if target
            .names
            .contains_key(&(Kind::Decoration, member.to_owned()))
        {
            self.refused
                .borrow_mut()
                .push(decoration_named_error(target, ns, member, span));
            return;
        }
        if let Some((other_kind, _)) = target.names.keys().find(|(_, n)| n == member) {
            self.refused.borrow_mut().push(SyntaxError {
                id: "contract-use-unknown-member",
                message: format!(
                    "`{ns}.{member}` is a {} from `{}`, not a value expression",
                    other_kind.what(),
                    target.shown
                ),
                span,
            });
            return;
        }
        self.refused
            .borrow_mut()
            .push(unknown_member_error(target, Kind::Call, ns, member, span));
    }

    /// Report a bare namespace alias `Ns` used in value position.
    pub(super) fn push_bare_namespace(&self, ns: &str, span: Span) {
        self.used_namespaces.borrow_mut().insert(ns.to_owned());
        let shown = self
            .namespaces
            .get(ns)
            .map(|t| t.shown.as_str())
            .unwrap_or(ns);
        self.refused.borrow_mut().push(SyntaxError {
            id: "contract-use-unknown-member",
            message: format!(
                "`{ns}` is a namespace alias for `{shown}`, not a value: reference a member as `{ns}.<Member>`"
            ),
            span,
        });
    }

    /// Report a local binder shadowing a namespace alias in this file (`LLP 1217.002` N1 §1).
    pub(super) fn check_binder_shadow(&self, name: &str, span: Span) {
        if let Some(target) = self.namespaces.get(name) {
            self.refused.borrow_mut().push(SyntaxError {
                id: "contract-use-shadows",
                message: format!(
                    "`{name}` shadows namespace alias `{name}` from `{}`: rename the binding or the namespace alias",
                    target.shown
                ),
                span,
            });
        }
    }

    /// Record a lazily referenced namespace-qualified atom `ns.member` -> `mangled`,
    /// refusing per-file bare-name collisions (`contract-use-atom-collision`).
    pub(super) fn record_lazy_atom(
        &self,
        ns: &str,
        member: &str,
        mangled: &str,
        span: Span,
    ) -> bool {
        if let Some(existing) = self.existing_atoms.get(member) {
            if existing != mangled {
                self.refused.borrow_mut().push(SyntaxError {
                    id: "contract-use-atom-collision",
                    message: format!(
                        "atom `{ns}.{member}` collides with another visible atom `{member}` in this file: import one explicitly with `use {{ {member} as <alias> }} from \"...\"`"
                    ),
                    span,
                });
                return false;
            }
        }
        let mut lazy = self.lazy_atoms.borrow_mut();
        if let Some(existing) = lazy.get(member) {
            if existing != mangled {
                self.refused.borrow_mut().push(SyntaxError {
                    id: "contract-use-atom-collision",
                    message: format!(
                        "atom `{ns}.{member}` collides with another namespace-imported atom `{member}` in this file: import one explicitly with `use {{ {member} as <alias> }} from \"...\"`"
                    ),
                    span,
                });
                return false;
            }
        } else {
            lazy.insert(member.to_owned(), mangled.to_owned());
        }
        true
    }

    /// Rewrite any `Ns.atom` tokens inside `atoms="..."` to bare member names while
    /// lazily registering `(member, mangled)` in `self.lazy_atoms` (`LLP 1217.002` N3).
    pub(super) fn rewrite_atoms_str(
        &self,
        text: &mut String,
        span: Span,
    ) -> Result<(), SyntaxError> {
        if !text.contains('.') {
            return Ok(());
        }
        let mut changed = false;
        let mut out = Vec::new();
        for tok in text.split_whitespace() {
            if let Some((ns, member)) = self.split_qualified(tok) {
                if let Some(mangled) = self.resolve_qualified(Kind::Atom, ns, member, span)? {
                    if self.record_lazy_atom(ns, member, mangled, span) {
                        out.push(member.to_owned());
                        changed = true;
                        continue;
                    }
                }
            }
            out.push(tok.to_owned());
        }
        if changed {
            *text = out.join(" ");
        }
        Ok(())
    }

    /// Rename a bare or namespace-qualified enum name (for `EnumVariant`, `EnumMatch`,
    /// and route param enum annotations).
    pub(super) fn rename_enum_name(
        &self,
        name: &mut String,
        span: Span,
    ) -> Result<(), SyntaxError> {
        if let Some((ns, member)) = self.split_qualified(name) {
            if let Some(to) = self.resolve_qualified(Kind::Call, ns, member, span)? {
                if self.enums.contains(to) {
                    *name = to.to_owned();
                } else {
                    self.push_not_enum(ns, member, span);
                }
            }
            return Ok(());
        }
        if self.names.contains_key(&(Kind::Call, name.clone())) {
            self.rename(Kind::Call, name, span)?;
        }
        Ok(())
    }
}

fn check_member_boundary(
    target: &NamespaceTarget,
    _ns: &str,
    member: &str,
    span: Span,
) -> Option<SyntaxError> {
    if target.collections.contains(member) {
        return Some(SyntaxError {
            id: "contract-use-collection",
            message: format!(
                "`{member}` is a collection; declare the collection in the file that uses it"
            ),
            span,
        });
    }
    if let Some((id, section, package)) = target.unadmitted.get(member) {
        return Some(SyntaxError {
            id,
            message: format!(
                "`{package}` declares `{member}` under `{section}`, which is not admitted from Contract in this slice. Remove this import."
            ),
            span,
        });
    }
    None
}

fn restricted_module_error(
    is_bytes: bool,
    declared: &str,
    package: &str,
    span: Span,
) -> SyntaxError {
    if is_bytes {
        SyntaxError {
            id: "contract-module-bytes",
            message: format!(
                "`{declared}` of `{package}` carries bytes, which Contract has none of: call it in `app.ts` and send Contract what it needs (LLP 1133.006 D8)"
            ),
            span,
        }
    } else {
        SyntaxError {
            id: "module-name-data-only",
            message: format!(
                "`{declared}` of `{package}` is called from data code alone (LLP 1133.011 D12): its answer would become a mutation's value in `state`; call it in `app.ts`, and send what the server answers"
            ),
            span,
        }
    }
}

fn decoration_named_error(
    target: &NamespaceTarget,
    ns: &str,
    member: &str,
    span: Span,
) -> SyntaxError {
    SyntaxError {
        id: "contract-use-decoration-named",
        message: format!(
            "decoration `{member}` from `{}` cannot be referenced via namespace `{ns}` (`P9`): import it explicitly with `use {{ {member} }} from \"{}\"`",
            target.shown, target.specifier
        ),
        span,
    }
}

fn unknown_member_error(
    target: &NamespaceTarget,
    kind: Kind,
    ns: &str,
    member: &str,
    span: Span,
) -> SyntaxError {
    let mut of_kind: Vec<&str> = target
        .names
        .keys()
        .filter(|(k, _)| *k == kind)
        .map(|(_, n)| n.as_str())
        .collect();
    of_kind.sort();
    let other_kind = target
        .names
        .keys()
        .find(|(k, n)| *k != kind && n == member)
        .map(|(k, _)| k.what());
    let detail = if let Some(actual) = other_kind {
        format!(
            "`{ns}.{member}` is a {actual} in `{}`, not a {}",
            target.shown,
            kind.what()
        )
    } else if of_kind.is_empty() {
        format!(
            "`{}` exports no {} `{member}` (via namespace `{ns}`)",
            target.shown,
            kind.what()
        )
    } else {
        let preview: Vec<String> = of_kind
            .iter()
            .take(8)
            .map(|n| format!("`{ns}.{n}`"))
            .collect();
        let suffix = if of_kind.len() > 8 { ", ..." } else { "" };
        format!(
            "`{}` exports no {} `{member}` (via namespace `{ns}`); available: {}{suffix}",
            target.shown,
            kind.what(),
            preview.join(", ")
        )
    };
    SyntaxError {
        id: "contract-use-unknown-member",
        message: detail,
        span,
    }
}
