//! Account sources publish only the projections admitted by LLP 1172.009 E5.
use crate::{err, Shapes, Ty, TypeError};
use contract_syntax::{CollectionPartition, File, ResourceDecl, Span};

const RESOURCE: &str =
    "declare `resource account = exactAccount() as shape Account` in the root component";

pub(crate) fn partition(file: &File) -> Result<(), TypeError> {
    let Some(CollectionPartition { span }) =
        file.collections().iter().find_map(|decl| decl.partition)
    else {
        return Ok(());
    };
    if file.components[0]
        .resources
        .iter()
        .any(|r| r.source == "exactAccount")
    {
        Ok(())
    } else {
        err("type-account-partition", RESOURCE, span)
    }
}

pub(crate) fn other(name: &str, span: Span) -> Result<(), TypeError> {
    match name {
        "exactAccount" => err("type-account-resource", RESOURCE, span),
        "exactSignIn" | "exactSignOut" => err(
            "type-account-send",
            format!("use `send attempt = {name}()` with a declared mutation"),
            span,
        ),
        _ => Ok(()),
    }
}

pub(crate) fn resource(r: &ResourceDecl, ty: &Ty, shapes: &Shapes) -> Result<(), TypeError> {
    if r.source != "exactAccount" || !r.args.is_empty() || r.each.is_some() || r.pages.is_some() {
        return other(&r.source, r.span);
    }
    if r.keep {
        return err(
            "type-account-keep",
            "remove `keep` from `exactAccount()`",
            r.span,
        );
    }
    fields(&r.source, ty, shapes, r.span)
}

pub(crate) fn fields(
    name: &str,
    result: &Ty,
    shapes: &Shapes,
    span: Span,
) -> Result<(), TypeError> {
    let record_required = || TypeError {
        id: "type-account-shape",
        message: format!("`{name}` requires a declared record shape with its public fields"),
        span,
    };
    let Ty::Record(shape) = result else {
        return Err(record_required());
    };
    let fields = shapes.map.get(shape).ok_or_else(record_required)?;
    let account = name == "exactAccount";
    if account && fields.is_empty() {
        return Err(record_required());
    }
    for (field, ty) in fields {
        let expected = match (account, field.as_str()) {
            (true, field)
                if exact_plan::account_field(field) == Some(exact_plan::TypeKind::String) =>
            {
                Some(&Ty::String)
            }
            (false, "code" | "message") => Some(&Ty::String),
            (false, "ok" | "retryable") => Some(&Ty::Bool),
            _ => None,
        };
        if expected != Some(ty) {
            return err("type-account-shape", format!("`{name}` cannot expose `{field}: {ty}`: secrets never enter Contract values (LLP 1172.009 E5); use only its public fields"), span);
        }
    }
    Ok(())
}
