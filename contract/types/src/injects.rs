//! Provider checks along component paths, bounded by emitted site depth.

use super::{err, infer, Ref, Scope, Ty, TypeError, Types};
use crate::checks::can_unify;
use contract_syntax::{Binding, File, Node};
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

struct InjectCache<'a> {
    component_index: HashMap<&'a str, usize>,
    scopes: HashMap<usize, Scope>,
    /// For non-`slot` components, the minimum `(depth, site_depth)` that has already
    /// succeeded under a given `(component_index, providers_signature)`. A subsequent
    /// visit with the same signature and `depth <= min_depth && site_depth <= min_site_depth`
    /// is guaranteed to stay within both depth bounds and check identical injects.
    checked: HashMap<(usize, u64), (u32, usize)>,
}

impl<'a> InjectCache<'a> {
    fn new(file: &'a File) -> Self {
        let mut component_index = HashMap::with_capacity(file.components.len());
        for (idx, c) in file.components.iter().enumerate() {
            component_index.entry(c.name.as_str()).or_insert(idx);
        }
        Self {
            component_index,
            scopes: HashMap::new(),
            checked: HashMap::new(),
        }
    }

    fn scope(&mut self, target: usize, types: &Types, file: &File) -> Scope {
        self.scopes
            .entry(target)
            .or_insert_with(|| {
                types.component_scope(&file.components[target], &types.components[target])
            })
            .clone()
    }
}

fn provides_signature(provides: &[Provider<'_>]) -> u64 {
    let mut visible: BTreeMap<&str, (&Ty, bool, contract_syntax::Span)> = BTreeMap::new();
    for p in provides {
        visible.insert(
            p.binding.name.as_str(),
            (&p.ty, p.computed_action, p.binding.span),
        );
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    visible.len().hash(&mut hasher);
    for (name, (ty, computed_action, span)) in visible {
        name.hash(&mut hasher);
        format!("{ty:?}").hash(&mut hasher);
        computed_action.hash(&mut hasher);
        span.hash(&mut hasher);
    }
    hasher.finish()
}

#[derive(Clone)]
struct Provider<'a> {
    binding: &'a Binding,
    ty: Ty,
    computed_action: bool,
}

impl<'a> Provider<'a> {
    fn new(
        binding: &'a Binding,
        scope: &Scope,
        types: &Types,
        file: &File,
    ) -> Result<Self, TypeError> {
        Ok(Self {
            binding,
            ty: infer(&binding.expr, scope, &types.shapes)?,
            computed_action: super::uses::computed_action(&binding.expr, scope, types, file),
        })
    }
}

/// A slot's fill, checked where `children` stands with its caller's scope
/// and providers (LLP 1035.005.000 D9: the slot's own section does not
/// reach it).
#[derive(Clone)]
struct Fill<'a> {
    nodes: &'a [Node],
    scope: Scope,
    provides: Vec<Provider<'a>>,
    outer: Option<Box<Fill<'a>>>,
}

/// Check the concrete provider path to every inject after component typing:
/// `provides` is the root's `provide` section, `scope` its scope.
pub(super) fn check_injects<'a>(
    nodes: &'a [Node],
    provides: &'a [Binding],
    scope: &Scope,
    types: &Types,
    file: &'a File,
) -> Result<(), TypeError> {
    let mut provided = Vec::new();
    for b in provides {
        provided.push(Provider::new(b, scope, types, file)?);
    }
    let mut cache = InjectCache::new(file);
    check_inject_nodes(
        nodes,
        scope,
        types,
        file,
        &mut provided,
        None,
        0,
        0,
        &mut cache,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_inject_nodes<'a>(
    nodes: &'a [Node],
    scope: &Scope,
    types: &Types,
    file: &'a File,
    provides: &mut Vec<Provider<'a>>,
    fill: Option<&Fill<'a>>,
    depth: u32,
    site_depth: usize,
    cache: &mut InjectCache<'a>,
) -> Result<(), TypeError> {
    for node in nodes {
        let is_site = !matches!(node, Node::Use { .. } | Node::Children { .. });
        if is_site && site_depth >= 256 {
            return err(
                "syntax-inline-depth",
                "inlined views nest more than 256 sites deep",
                node.span(),
            );
        }
        let next_site_depth = site_depth + usize::from(is_site);
        match node {
            Node::Element { children, .. } => {
                check_inject_nodes(
                    children,
                    scope,
                    types,
                    file,
                    provides,
                    fill,
                    depth,
                    next_site_depth,
                    cache,
                )?;
            }
            Node::Use {
                name,
                children,
                span,
                ..
            } => {
                // A use of an unknown component was refused and never expanded.
                let Some(&target) = cache.component_index.get(name.as_str()) else {
                    continue;
                };
                let target_c = &file.components[target];
                let target_t = &types.components[target];
                for (j, inject) in target_c.injects.iter().enumerate() {
                    let Some(provider) = provides
                        .iter()
                        .rev()
                        .find(|p| p.binding.name == inject.name)
                    else {
                        continue;
                    };
                    let Provider {
                        binding,
                        ty: got,
                        computed_action,
                    } = provider;
                    let want = &target_t.props[target_c.props.len() + j];
                    if matches!(want, Ty::Action(_)) {
                        super::uses::check_action_binding(
                            &binding.name,
                            &binding.expr,
                            binding.span,
                            *computed_action,
                            true,
                        )?;
                    }
                    if !can_unify(want, got) {
                        return err(
                            "type-provide",
                            format!(
                                "the provided `{}` is `{got}`, but `{name}` injects `{want}`",
                                inject.name
                            ),
                            binding.span,
                        );
                    }
                }
                if depth >= 32 {
                    return err(
                        "syntax-inline-depth",
                        format!("component `{name}` nests too deeply (a cycle?)"),
                        *span,
                    );
                }
                // Only memoize components that do not declare a `slot`: a `slot`
                // component's view renders the caller's particular `fill` in its
                // captured caller context, so a valid first use must never suppress
                // a refusal inside a later use's fill (`LLP 1239.000` D2.8).
                let memo_key = (!target_c.slot).then(|| (target, provides_signature(provides)));
                if let Some(key) = memo_key {
                    if let Some(&(ok_depth, ok_site_depth)) = cache.checked.get(&key) {
                        if depth <= ok_depth && next_site_depth <= ok_site_depth {
                            continue;
                        }
                    }
                }
                let target_scope = cache.scope(target, types, file);
                let child_fill = target_c.slot.then(|| Fill {
                    nodes: children,
                    scope: scope.clone(),
                    provides: provides.clone(),
                    outer: fill.cloned().map(Box::new),
                });
                let outer = provides.len();
                for b in &target_c.provides {
                    provides.push(Provider::new(b, &target_scope, types, file)?);
                }
                let checked = check_inject_nodes(
                    &target_c.view,
                    &target_scope,
                    types,
                    file,
                    provides,
                    child_fill.as_ref(),
                    depth + 1,
                    next_site_depth,
                    cache,
                );
                provides.truncate(outer);
                checked?;
                if let Some(key) = memo_key {
                    let entry = cache.checked.entry(key).or_insert((depth, next_site_depth));
                    entry.0 = entry.0.max(depth);
                    entry.1 = entry.1.max(next_site_depth);
                }
            }
            Node::Children { .. } => {
                if let Some(fill) = fill {
                    check_inject_nodes(
                        fill.nodes,
                        &fill.scope,
                        types,
                        file,
                        &mut fill.provides.clone(),
                        fill.outer.as_deref(),
                        depth,
                        next_site_depth,
                        cache,
                    )?;
                }
            }
            Node::When {
                then, otherwise, ..
            } => {
                check_inject_nodes(
                    then,
                    scope,
                    types,
                    file,
                    provides,
                    fill,
                    depth,
                    next_site_depth,
                    cache,
                )?;
                check_inject_nodes(
                    otherwise,
                    scope,
                    types,
                    file,
                    provides,
                    fill,
                    depth,
                    next_site_depth,
                    cache,
                )?;
            }
            Node::Each {
                var,
                index,
                list,
                body,
                ..
            } => {
                let ty = infer(list, scope, &types.shapes)?;
                let (Ty::List(item) | Ty::BoundedList(item, _)) = ty else {
                    return err(
                        "type-each-list",
                        format!("`for` needs a list, given `{ty}`"),
                        list.span(),
                    );
                };
                let mut inner = scope.clone();
                inner.push_each(var, index.as_deref(), *item);
                check_inject_nodes(
                    body,
                    &inner,
                    types,
                    file,
                    provides,
                    fill,
                    depth,
                    next_site_depth,
                    cache,
                )?;
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                let ty = infer(subject, scope, &types.shapes)?;
                let Ty::Option(item) = ty else {
                    return err(
                        "type-match-subject",
                        format!("`match` needs an option, given `{ty}`"),
                        subject.span(),
                    );
                };
                let mut inner = scope.clone();
                inner.push_region(Some((some.0.clone(), Ref::Bound(0), *item)));
                check_inject_nodes(
                    &some.1,
                    &inner,
                    types,
                    file,
                    provides,
                    fill,
                    depth,
                    next_site_depth,
                    cache,
                )?;
                let mut none_scope = scope.clone();
                none_scope.push_region(None);
                check_inject_nodes(
                    none,
                    &none_scope,
                    types,
                    file,
                    provides,
                    fill,
                    depth,
                    next_site_depth,
                    cache,
                )?;
            }
            Node::MatchArms {
                subject,
                outcome,
                arms,
                ..
            } => check_inject_match_arms(
                subject,
                outcome.as_deref(),
                arms,
                scope,
                types,
                file,
                provides,
                fill,
                depth,
                next_site_depth,
                cache,
            )?,
            Node::Let {
                name, value, body, ..
            } => check_inject_let(
                name,
                value,
                body,
                scope,
                types,
                file,
                provides,
                fill,
                depth,
                next_site_depth,
                cache,
            )?,
            Node::WithStyle { body, .. } | Node::Section { body, .. } => {
                check_inject_nodes(
                    body,
                    scope,
                    types,
                    file,
                    provides,
                    fill,
                    depth,
                    next_site_depth,
                    cache,
                )?;
            }
            Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {}
        }
    }
    Ok(())
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn check_inject_match_arms<'a>(
    subject: &contract_syntax::Expr,
    outcome: Option<&contract_syntax::ast::vnext::OutcomeSubject>,
    arms: &'a [contract_syntax::ViewMatchArm],
    scope: &Scope,
    types: &Types,
    file: &'a File,
    provides: &mut Vec<Provider<'a>>,
    fill: Option<&Fill<'a>>,
    depth: u32,
    next_site_depth: usize,
    cache: &mut InjectCache<'a>,
) -> Result<(), TypeError> {
    let kind = crate::match_arms::classify(subject, outcome, scope, &types.shapes)?;
    for arm in arms {
        let mut inner = scope.clone();
        inner.push_region(None);
        let binds = crate::match_arms::arm_bindings_lenient(&kind, &arm.pattern, &types.shapes);
        if !binds.is_empty() {
            inner.push(
                binds
                    .into_iter()
                    .enumerate()
                    .map(|(i, (b, t))| (b, Ref::Local(i as u32), t))
                    .collect(),
            );
        }
        check_inject_nodes(
            &arm.body,
            &inner,
            types,
            file,
            provides,
            fill,
            depth,
            next_site_depth,
            cache,
        )?;
    }
    Ok(())
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn check_inject_let<'a>(
    name: &str,
    value: &contract_syntax::Expr,
    body: &'a [Node],
    scope: &Scope,
    types: &Types,
    file: &'a File,
    provides: &mut Vec<Provider<'a>>,
    fill: Option<&Fill<'a>>,
    depth: u32,
    next_site_depth: usize,
    cache: &mut InjectCache<'a>,
) -> Result<(), TypeError> {
    let ty = infer(value, scope, &types.shapes).unwrap_or(Ty::Unknown);
    let mut inner = scope.clone();
    inner.push(vec![(name.to_owned(), Ref::Local(0), ty)]);
    check_inject_nodes(
        body,
        &inner,
        types,
        file,
        provides,
        fill,
        depth,
        next_site_depth,
        cache,
    )
}
