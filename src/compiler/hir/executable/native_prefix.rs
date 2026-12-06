//! An unsaturated native application retains checked arguments without
//! invoking the operation. Widely typed containers and callable results
//! cannot supply this authority without an exact producer.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativePrefixSite {
    pub(crate) origin: ExprId,
    pub(crate) template: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) bound: u16,
    pub(crate) width: u16,
    pub(crate) predicate: Option<RetainedPredicate>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RetainedPredicate {
    pub(crate) body: ExprId,
    pub(crate) bound: u16,
}

impl NativePrefixSite {
    pub(crate) fn supports(operation: CoreOp) -> bool {
        Self::arity(operation).is_some()
    }

    pub(crate) fn arity(operation: CoreOp) -> Option<u16> {
        let arity = match operation {
            CoreOp::QueryLimit
            | CoreOp::QueryFilter
            | CoreOp::CrossJoin
            | CoreOp::Extend
            | CoreOp::Take
            | CoreOp::Drop => 2,
            CoreOp::Slice => 3,
            _ => return None,
        };
        let spec = crate::builtins::for_operation(operation)?;
        (spec.arity == usize::from(arity)).then_some(arity)
    }

    pub(crate) fn query_filter_predicate(signature: &Type) -> Option<Type> {
        let Type::Fun(input, output) = signature else {
            return None;
        };
        let row = input.query_row()?;
        equivalent_type(row, output.query_row()?)
            .then(|| Type::Fun(Box::new(row.clone()), Box::new(Type::Prim(Prim::B))))
    }
}

pub(super) fn abstract_future_row(ty: &Type) -> bool {
    let Type::Fun(input, _) = ty else {
        return false;
    };
    matches!(input.as_ref(), Type::Table(row) if matches!(row.as_ref(), Type::Var(_)))
        || matches!(input.query_row(), Some(Type::Var(_)))
}

pub(super) fn open_predicate(ty: &Type) -> bool {
    matches!(ty, Type::Fun(input, output)
        if **output == Type::Prim(Prim::B)
            && matches!(input.as_ref(), Type::Record(row) if row.tail.is_some()))
}

pub(super) fn returned_predicate(source: &HirProgram, origin: ExprId) -> Option<ExprId> {
    let node = source.node(origin);
    if !open_predicate(&node.ty) {
        return None;
    }
    match &node.kind {
        ExprKind::Closure { body, formals } if formals.len() == 1 => Some(*body),
        ExprKind::Reference(Target::Symbol(symbol)) => source
            .groups
            .iter()
            .flatten()
            .find(|def| {
                def.symbol == *symbol
                    && def.formals.len() == 1
                    && signature_instance_in(Some(source), &def.scheme.ty, &node.ty)
            })
            .map(|def| def.body),
        ExprKind::Block {
            suspended: false,
            steps,
            tail: Some(tail),
        } if equivalent_type(&node.ty, &source.node(*tail).ty) => {
            let returned = source.node(*tail);
            match &returned.kind {
                ExprKind::Closure { body, formals } if formals.len() == 1 => Some(*body),
                ExprKind::Reference(Target::Symbol(symbol)) => steps.iter().find_map(|step| {
                    let Step::Define(def) = step else {
                        return None;
                    };
                    (def.symbol == *symbol
                        && def.formals.len() == 1
                        && signature_instance_in(Some(source), &def.scheme.ty, &returned.ty))
                    .then_some(def.body)
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NativeValue {
    Callable { template: ExprId, bound: u16 },
    Predicate(RetainedPredicate),
    Aggregate,
}

#[derive(Default)]
pub(super) struct NativePrefixes {
    values: HashMap<ExprId, NativeValue>,
    sites: HashMap<ExprId, NativePrefixSite>,
    predicates: HashSet<ExprId>,
    predicate_calls: HashMap<ExprId, ExprId>,
    predicate_values: HashMap<ExprId, ExprId>,
}

impl NativePrefixes {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        generalized_values: &HashSet<ExprId>,
    ) -> Self {
        let mut prefixes = Self::default();
        prefixes.derive_predicate_returns(source, bindings, definitions, generalized_values);
        if !scopes.native_templates().any(|id| {
            matches!(source.node(id).kind, ExprKind::Reference(Target::Builtin(operation))
                if NativePrefixSite::supports(operation))
        }) {
            return prefixes;
        }
        let mut planner = Planner {
            source,
            bindings,
            scopes,
            generalized_values,
            prefixes,
            visited: HashSet::new(),
        };
        for id in (0..source.arena.len()).map(ExprId) {
            planner.value(id, 32);
        }
        let mut predicates = HashSet::new();
        for site in planner.prefixes.sites.values() {
            if site.predicate.is_none() {
                continue;
            }
            if let ExprKind::Call(_, operands) = &source.node(site.origin).kind {
                let [_, operand] = operands.as_slice() else {
                    continue;
                };
                let mut path = Vec::new();
                if planner.predicate(*operand, 32, &mut path).is_some() {
                    predicates.extend(path);
                }
            }
        }
        planner.prefixes.predicates.extend(predicates);
        planner.prefixes
    }

    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.values.contains_key(&origin)
            || self.predicates.contains(&origin)
            || self.predicate_values.contains_key(&origin)
    }

    pub(super) fn site(&self, origin: ExprId) -> Option<NativePrefixSite> {
        self.sites.get(&origin).copied()
    }

    pub(super) fn predicate_return(&self, origin: ExprId) -> Option<ExprId> {
        self.predicate_calls.get(&origin).copied()
    }

    fn derive_predicate_returns(
        &mut self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        definitions: &[&Definition],
        generalized_values: &HashSet<ExprId>,
    ) {
        let factories: HashMap<_, _> = definitions
            .iter()
            .filter_map(|&def| {
                let body = returned_predicate(source, def.body)?;
                checked_returned_row_signature(source, def)
                    .is_some()
                    .then_some((def.symbol, (def, body)))
            })
            .collect();
        if factories.is_empty() {
            return;
        }
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Symbol(symbol), args) = &node.kind else {
                continue;
            };
            let origin = ExprId(index);
            let Some((factory, body)) = factories.get(symbol) else {
                continue;
            };
            if !open_predicate(&node.ty)
                || generalized_values.contains(&origin)
                || node.lift_mode.is_some()
                || node.table_schema.is_some()
                || args.len() != factory.formals.len()
            {
                continue;
            }
            let fits = |pattern, instance| signature_instance_in(Some(source), pattern, instance);
            let signature = node.callee_type.as_ref().unwrap_or(&factory.scheme.ty);
            if !fits(&factory.scheme.ty, signature) {
                continue;
            }
            let output = args.iter().try_fold(signature, |ty, &argument| {
                let Type::Fun(input, output) = ty else {
                    return None;
                };
                equivalent_type(input, &source.node(argument).ty).then_some(output.as_ref())
            });
            if output.is_some_and(|output| equivalent_type(output, &node.ty)) {
                self.predicate_calls.insert(origin, *body);
                self.predicate_values.insert(origin, *body);
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if !open_predicate(&node.ty) {
                continue;
            }
            let origin = ExprId(index);
            let mut current = origin;
            for _ in 0..32 {
                if let Some(&body) = self.predicate_values.get(&current) {
                    self.predicate_values.insert(origin, body);
                    break;
                }
                let ExprKind::Load(symbol) = source.node(current).kind else {
                    break;
                };
                let Some(value) = bindings.immutable_value(symbol) else {
                    break;
                };
                if generalized_values.contains(&value)
                    || source.node(current).ty != source.node(value).ty
                {
                    break;
                }
                current = value;
            }
        }
    }

    pub(super) fn prefix_template(&self, origin: ExprId) -> Option<ExprId> {
        let NativeValue::Callable { template, bound } = self.values.get(&origin)? else {
            return None;
        };
        (*bound > 0).then_some(*template)
    }

    /// The remaining native formal can establish the annotation's exclusions
    /// when called. This check grants no row evidence to the factory.
    pub(super) fn checked_return(&self, source: &HirProgram, def: &Definition) -> bool {
        let Some(NativeValue::Callable { template, bound }) = self.values.get(&def.body) else {
            return false;
        };
        if *bound == 0 || def.formals.is_empty() {
            return false;
        }
        let ExprKind::Reference(Target::Builtin(operation)) = source.node(*template).kind else {
            return false;
        };
        let Some(arity) = NativePrefixSite::arity(operation) else {
            return false;
        };
        let Some(remaining) = remaining_type(&def.scheme.ty, def.formals.len()) else {
            return false;
        };
        remaining == &source.node(def.body).ty
            && checked_row_scheme(
                &def.scheme.ty,
                Some(&def.scheme),
                def.formals.len() + usize::from(arity - *bound),
            )
            .is_some()
    }
}

struct Planner<'a> {
    source: &'a HirProgram,
    bindings: &'a captura::CapturaBindings,
    scopes: &'a evidence_scope::EvidenceScopes,
    generalized_values: &'a HashSet<ExprId>,
    prefixes: NativePrefixes,
    visited: HashSet<ExprId>,
}

impl Planner<'_> {
    fn predicate(
        &self,
        origin: ExprId,
        fuel: u8,
        path: &mut Vec<ExprId>,
    ) -> Option<RetainedPredicate> {
        let fuel = fuel.checked_sub(1)?;
        let source = self.source;
        let node = source.node(origin);
        if node.lift_mode.is_some() || node.table_schema.is_some() {
            return None;
        }
        let unbound = |body| RetainedPredicate { body, bound: 0 };
        let predicate = if let Some(&body) = self.prefixes.predicate_values.get(&origin) {
            unbound(body)
        } else {
            match &node.kind {
                ExprKind::Reference(Target::Symbol(symbol)) if node.callee_type.is_none() => {
                    unbound(self.bindings.callable_body(*symbol)?)
                }
                ExprKind::Closure { body, .. } => unbound(*body),
                ExprKind::Load(symbol) => {
                    let value = self.bindings.immutable_value(*symbol)?;
                    if self.generalized_values.contains(&value) || source.node(value).ty != node.ty
                    {
                        return None;
                    }
                    self.predicate(value, fuel, path)?
                }
                ExprKind::Call(
                    Target::Builtin(apply @ (CoreOp::Apply | CoreOp::ApplyTuple)),
                    args,
                ) if node.callee_type.is_none() => {
                    let &[callee, operand] = args.as_slice() else {
                        return None;
                    };
                    let (name, supplied) = match (apply, &source.node(operand).ty) {
                        (CoreOp::Apply, ty) => ("@", std::slice::from_ref(ty)),
                        (CoreOp::ApplyTuple, Type::Tuple(types)) if types.len() >= 2 => {
                            ("@@", types.as_slice())
                        }
                        _ => return None,
                    };
                    if !matches!(&node.evidence, Some(Operation::Builtin(op)) if op == name) {
                        return None;
                    }
                    let output =
                        supplied
                            .iter()
                            .try_fold(&source.node(callee).ty, |ty, actual| {
                                let Type::Fun(input, output) = ty else {
                                    return None;
                                };
                                (actual.find_map(Type::variable_id).is_none()
                                    && equivalent_type(input, actual))
                                .then_some(output.as_ref())
                            })?;
                    if !equivalent_type(output, &node.ty) {
                        return None;
                    }
                    let mut inner = self.predicate(callee, fuel, path)?;
                    inner.bound = inner
                        .bound
                        .checked_add(u16::try_from(supplied.len()).ok()?)?;
                    inner
                }
                _ => return None,
            }
        };
        let descriptor = source.callable_descriptor(predicate.body)?;
        if descriptor.shape_contract.is_some()
            || usize::from(predicate.bound) >= descriptor.formals.len()
            || !signature_instance_in(
                Some(source),
                remaining_type(&descriptor.declared, usize::from(predicate.bound))?,
                &node.ty,
            )
        {
            return None;
        }
        path.push(origin);
        Some(predicate)
    }

    fn value(&mut self, origin: ExprId, remaining: u8) -> Option<NativeValue> {
        let remaining = remaining.checked_sub(1)?;
        if let Some(value) = self.prefixes.values.get(&origin) {
            return Some(*value);
        }
        let source = self.source;
        if source.node(origin).ty.find_map(Type::variable_id).is_none()
            || !self.visited.insert(origin)
        {
            return None;
        }
        let value = self.prove(origin, remaining)?;
        // Expansive prefix bindings keep their inferred monotype.
        if !matches!(value, NativeValue::Callable { bound: 0, .. })
            && self.generalized_values.contains(&origin)
        {
            self.prefixes.sites.remove(&origin);
            return None;
        }
        self.prefixes.values.insert(origin, value);
        Some(value)
    }

    fn prove(&mut self, origin: ExprId, remaining: u8) -> Option<NativeValue> {
        let source = self.source;
        let node = source.node(origin);
        let fits = |pattern, instance| signature_instance_in(Some(source), pattern, instance);
        if open_predicate(&node.ty) && !self.generalized_values.contains(&origin) {
            let mut path = Vec::new();
            if let Some(predicate) = self.predicate(origin, remaining, &mut path) {
                self.prefixes.predicates.extend(path);
                return Some(NativeValue::Predicate(predicate));
            }
        }
        match &node.kind {
            ExprKind::Reference(Target::Builtin(operation))
                if NativePrefixSite::supports(*operation)
                    && self.scopes.native_template(origin) =>
            {
                Some(NativeValue::Callable {
                    template: origin,
                    bound: 0,
                })
            }
            ExprKind::Load(symbol) => {
                let body = self.bindings.immutable_value(*symbol)?;
                fits(&source.node(body).ty, &node.ty).then_some(())?;
                self.value(body, remaining)
            }
            ExprKind::Block {
                suspended: false,
                tail: Some(tail),
                ..
            } if equivalent_type(&source.node(*tail).ty, &node.ty) => self.value(*tail, remaining),
            ExprKind::Call(Target::Builtin(apply @ (CoreOp::Apply | CoreOp::ApplyTuple)), args) => {
                let &[callee, operand] = args.as_slice() else {
                    return None;
                };
                let NativeValue::Callable { template, bound } = self.value(callee, remaining)?
                else {
                    return None;
                };
                let site = self.application(origin, *apply, template, bound, callee, operand)?;
                self.prefixes.sites.insert(origin, site);
                Some(NativeValue::Callable {
                    template,
                    bound: bound + site.width,
                })
            }
            ExprKind::Call(Target::Symbol(symbol), args) => {
                let body = self.bindings.callable_body(*symbol)?;
                let descriptor = source.callable_descriptor(body)?;
                if args.len() != descriptor.formals.len() || node.lift_mode.is_some() {
                    return None;
                }
                let mut signature = node.callee_type.as_ref().unwrap_or(&descriptor.declared);
                fits(&descriptor.declared, signature).then_some(())?;
                for &argument in args {
                    let Type::Fun(input, output) = signature else {
                        return None;
                    };
                    if !equivalent_type(input, &source.node(argument).ty) {
                        return None;
                    }
                    signature = output;
                }
                if !equivalent_type(signature, &node.ty) {
                    return None;
                }
                self.value(body, remaining)
            }
            ExprKind::Tuple(items) => {
                let Type::Tuple(types) = &node.ty else {
                    return None;
                };
                if items.len() != types.len() {
                    return None;
                }
                self.aggregate(items.iter().copied().zip(types), remaining)
            }
            ExprKind::Record(fields) => {
                let Type::Record(row) = &node.ty else {
                    return None;
                };
                if row.tail.is_some() || fields.len() != row.fields.len() {
                    return None;
                }
                let fields = fields.iter().map(|(label, id)| {
                    let (_, ty) = row.fields.iter().find(|(name, _)| name == label.as_ref())?;
                    Some((*id, ty))
                });
                self.aggregate(fields.collect::<Option<Vec<_>>>()?.into_iter(), remaining)
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                let choice = self.value(*otherwise, remaining)?;
                (equivalent_type(&source.node(*otherwise).ty, &node.ty)
                    && branches.iter().all(|(_, arm)| {
                        equivalent_type(&source.node(*arm).ty, &node.ty)
                            && self.value(*arm, remaining) == Some(choice)
                    }))
                .then_some(choice)
            }
            _ => None,
        }
    }

    fn application(
        &self,
        origin: ExprId,
        apply: CoreOp,
        template: ExprId,
        bound: u16,
        callee: ExprId,
        operand: ExprId,
    ) -> Option<NativePrefixSite> {
        let source = self.source;
        let template_node = source.node(template);
        let ExprKind::Reference(Target::Builtin(operation)) = template_node.kind else {
            return None;
        };
        let arity = NativePrefixSite::arity(operation)?;
        let application = source.node(origin);
        let signature = &source.node(callee).ty;
        let operand_type = &source.node(operand).ty;
        let (name, supplied) = match (apply, operand_type) {
            (CoreOp::Apply, ty) => ("@", std::slice::from_ref(ty)),
            (CoreOp::ApplyTuple, Type::Tuple(items))
                if operation == CoreOp::Slice && items.len() == 2 =>
            {
                ("@@", items.as_slice())
            }
            _ => return None,
        };
        let width = u16::try_from(supplied.len()).ok()?;
        let consumed = bound.checked_add(width)?;
        let template_type = remaining_type(&template_node.ty, usize::from(bound))?;
        if consumed >= arity
            || application.lift_mode.is_some()
            || application.callee_type.is_some()
            || !matches!(&application.evidence, Some(Operation::Builtin(op)) if op == name)
            || application.table_schema != source.instance_schema(&application.ty)
            || !signature_instance_in(Some(source), template_type, signature)
        {
            return None;
        }
        let mut output = signature;
        let mut predicate = None;
        for actual in supplied {
            let Type::Fun(input, rest) = output else {
                return None;
            };
            if !equivalent_type(input, actual)
                || operation == CoreOp::Slice && *actual != Type::Prim(Prim::N)
            {
                return None;
            }
            if operation == CoreOp::QueryFilter {
                let checked = NativePrefixSite::query_filter_predicate(rest)?;
                if !equivalent_type(&checked, actual) {
                    return None;
                }
                let retained = self.predicate(operand, 32, &mut Vec::new())?;
                let descriptor = source.callable_descriptor(retained.body)?;
                if descriptor.formals.len() != usize::from(retained.bound) + 1 {
                    return None;
                }
                predicate = Some(retained);
            } else if !self.scopes.witnessed_native_operand(operand, actual) {
                return None;
            }
            output = rest;
        }
        let future = remaining_type(output, usize::from(arity - consumed - 1))?;
        (matches!(future, Type::Fun(_, _))
            && (has_residual_row(output) || abstract_future_row(future))
            && equivalent_type(output, &application.ty))
        .then_some(NativePrefixSite {
            origin,
            template,
            operation,
            bound,
            width,
            predicate,
        })
    }

    fn aggregate<'a>(
        &mut self,
        children: impl Iterator<Item = (ExprId, &'a Type)>,
        remaining: u8,
    ) -> Option<NativeValue> {
        let mut has_prefix = false;
        for (id, expected) in children {
            let actual = &self.source.node(id).ty;
            if !equivalent_type(actual, expected) {
                return None;
            }
            if actual.find_map(Type::variable_id).is_some() {
                has_prefix |= !matches!(
                    self.value(id, remaining)?,
                    NativeValue::Callable { bound: 0, .. }
                );
            }
        }
        has_prefix.then_some(NativeValue::Aggregate)
    }
}

pub(super) fn remaining_type(mut signature: &Type, arity: usize) -> Option<&Type> {
    for _ in 0..arity {
        let Type::Fun(_, result) = signature else {
            return None;
        };
        signature = result;
    }
    Some(signature)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFIX: &str = r#"<< query
limit:n -> query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := &query.limit
other:n -> query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := &query.limit
kept := @ limit 1n
"#;

    fn evidence(source: &HirProgram) -> evidence_scope::EvidenceScopes {
        evidence_scope::EvidenceScopes::derive(source, &captura::CapturaBindings::new(source, true))
            .unwrap()
    }

    #[test]
    fn native_prefix_call_requires_the_exact_source_and_template() {
        let syntax = crate::parser::parse(PREFIX).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let admit = || lower::complete_startup(ir).expect("verified pending prefix startup");
        let mut image = admit();
        verify::module(ir, &image).unwrap();
        let (slot, original) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(slot, call)| match call.callee {
                Callee::NativePrefix(site) => Some((slot, site)),
                _ => None,
            })
            .unwrap();
        let scopes = evidence(source);
        let other = scopes
            .native_templates()
            .find(|&origin| origin != original.template)
            .unwrap();
        for forged in [
            NativePrefixSite {
                origin: other,
                ..original
            },
            NativePrefixSite {
                template: other,
                ..original
            },
            NativePrefixSite {
                operation: CoreOp::CrossJoin,
                ..original
            },
            NativePrefixSite {
                bound: 1,
                ..original
            },
            NativePrefixSite {
                width: 2,
                ..original
            },
        ] {
            image.sites[slot].callee = Callee::NativePrefix(forged);
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[slot].callee = Callee::Indirect;
        assert!(verify::module(ir, &image).is_err());
        let mut forged = admit();
        forged.sites[slot].operands.width += 1;
        assert!(verify::module(ir, &forged).is_err());
    }

    #[test]
    fn pending_value_checks_operand_result_and_monotype() {
        let syntax = crate::parser::parse(PREFIX).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let definition = source.groups.iter().flatten().last().unwrap();
        let origin = definition.body;
        let ExprKind::Call(_, args) = &source.node(origin).kind else {
            unreachable!()
        };
        assert!(evidence(source).native_prefix_site(origin).is_some());

        let mut forged = source.clone();
        forged.arena[args[1].0].ty = Type::Prim(Prim::S);
        assert!(evidence(&forged).native_prefix_site(origin).is_none());
        let mut forged = source.clone();
        let Type::Fun(_, result) = &mut forged.arena[origin.0].ty else {
            unreachable!()
        };
        **result = Type::Prim(Prim::N);
        assert!(evidence(&forged).native_prefix_site(origin).is_none());

        let mut forged = source.clone();
        let definition = forged.groups.iter_mut().flatten().last().unwrap();
        let tail = definition.scheme.ty.find_map(Type::variable_id).unwrap();
        definition.scheme.vars.push(tail);
        assert!(evidence(&forged).native_prefix_site(origin).is_none());
    }

    #[test]
    fn slice_prefixes_check_each_natural_stage_and_the_tuple_width() {
        let syntax = crate::parser::parse(
            r#"<< df
window:n -> n -> #.{id:z, | ~r} -> #.{id:z, | ~r} := &sect
start := @ window 1n
kept := @ start 2n
tuple := @@ window (1n, 2n)
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let scopes = evidence(source);
        let mut sites: Vec<_> = (0..source.arena.len())
            .filter_map(|id| scopes.native_prefix_site(ExprId(id)))
            .collect();
        assert!(sites.iter().all(|site| site.operation == CoreOp::Slice));
        sites.sort_by_key(|site| (site.bound, site.width));
        assert_eq!(
            sites
                .iter()
                .map(|site| (site.bound, site.width))
                .collect::<Vec<_>>(),
            [(0, 1), (0, 2), (1, 1)]
        );

        let tuple = sites[1].origin;
        let ExprKind::Call(_, args) = &source.node(tuple).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        let Type::Tuple(items) = &mut forged.arena[args[1].0].ty else {
            unreachable!()
        };
        items[1] = Type::Prim(Prim::Z);
        assert!(evidence(&forged).native_prefix_site(tuple).is_none());

        let mut image = lower::complete_startup(ir).expect("verified serial and tuple prefixes");
        verify::module(ir, &image).unwrap();
        let retained = image
            .sites
            .iter_mut()
            .find(|call| call.callee == Callee::NativePrefix(sites[1]))
            .unwrap();
        retained.callee = Callee::NativePrefix(NativePrefixSite {
            width: 1,
            ..sites[1]
        });
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn slice_factory_can_return_a_single_bound_with_an_abstract_future_row() {
        let syntax = crate::parser::parse(
            r#"<< df
window:n -> n -> #~a -> #~a := &sect
hold(start:n):n -> #~a -> #~a := @ window start
kept := hold 1n
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("verified abstract Slice factory");
        verify::module(ir, &image).unwrap();
        assert!(image.sites.iter().any(|call| {
            call.native_prefix_return.is_some() && matches!(call.callee, Callee::Direct(_))
        }));
    }

    #[test]
    fn symbolic_factory_return_requires_its_exact_native_template() {
        let syntax = crate::parser::parse(
            r#"<< query
limit:n -> query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := &query.limit
other:n -> query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := &query.limit
hold(value:n):query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := @ limit value
kept := hold 1n
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::complete_startup(ir).expect("verified factory publication");
        verify::module(ir, &image).unwrap();
        let (slot, template) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(slot, call)| Some((slot, call.native_prefix_return?)))
            .unwrap();
        let scopes = evidence(ir.program());
        let other = scopes
            .native_templates()
            .find(|&origin| origin != template)
            .unwrap();
        for forged in [None, Some(other)] {
            image.sites[slot].native_prefix_return = forged;
            assert!(verify::module(ir, &image).is_err());
        }
    }

    #[test]
    fn symbolic_retained_columns_require_an_actual_formal_witness() {
        let syntax = crate::parser::parse(
            r#"<< df
attach:.{label:[~a]} -> #.{id:z, | ~r} -> #.{id:z, label:~a, | ~r} := &df.extend
prepare(labels:[~a]):#.{id:z, | ~r} -> #.{id:z, label:~a, | ~r} :=
    @ attach .{label := labels}
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let definition = source.groups.iter().flatten().last().unwrap();
        let origin = definition.body;
        assert!(evidence(source).native_prefix_site(origin).is_some());

        let mut forged = source.clone();
        let definition = forged.groups.iter_mut().flatten().last().unwrap();
        let Type::Fun(input, _) = &mut definition.scheme.ty else {
            unreachable!()
        };
        **input = Type::Prim(Prim::Unit);
        assert!(evidence(&forged).native_prefix_site(origin).is_none());
    }

    #[test]
    fn pending_query_filter_requires_the_exact_unary_predicate() {
        let syntax = crate::parser::parse(
            r#"<< query
filter:(.{id:z, | ~r} -> b) -> query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := &query.filter
keep(row:.{id:z, | ~r}):b := > (.id row) 0z
make(unit:()):query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := @ filter &keep
held := make ()
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let mut image = lower::complete_startup(ir).expect("verified pending query filter");
        verify::module(ir, &image).unwrap();
        let (index, site) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, call)| match call.callee {
                Callee::NativePrefix(site) if site.operation == CoreOp::QueryFilter => {
                    Some((index, site))
                }
                _ => None,
            })
            .unwrap();
        let kept = source.groups.iter().flatten().nth(1).unwrap().body;
        assert_eq!(
            site.predicate,
            Some(RetainedPredicate {
                body: kept,
                bound: 0
            })
        );
        image.sites[index].callee = Callee::NativePrefix(NativePrefixSite {
            predicate: Some(RetainedPredicate {
                body: site.template,
                bound: 0,
            }),
            ..site
        });
        assert!(verify::module(ir, &image).is_err());

        let ExprKind::Call(_, args) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        forged.arena[args[1].0].kind = ExprKind::Reference(Target::Builtin(CoreOp::Not));
        assert!(evidence(&forged).native_prefix_site(site.origin).is_none());
    }

    #[test]
    fn query_filter_rechecks_factory_body_and_user_predicate_prefix() {
        let syntax = crate::parser::parse(
            r#"<< query
filter:(.{id:z, | ~r} -> b) -> query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := &query.filter
keep(cutoff:z, row:.{id:z, | ~r}):b := > (.id row) cutoff
factory(cutoff:z):.{id:z, | ~r} -> b := \row -> > (.id row) cutoff
prepare(cutoff:z):query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := @ filter (@ &keep cutoff)
chosen := factory 2z
held := prepare 1z
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::complete_startup(ir).expect("verified predicate producers");
        verify::module(ir, &image).unwrap();
        let (factory_site, returned) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, call)| Some((index, call.predicate_return?)))
            .unwrap();
        let (prefix_site, native, predicate) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, call)| match call.callee {
                Callee::NativePrefix(native) => Some((index, native, native.predicate?)),
                _ => None,
            })
            .unwrap();
        assert_eq!(predicate.bound, 1);
        assert_ne!(predicate.body, returned);
        image.sites[factory_site].predicate_return = Some(predicate.body);
        assert!(verify::module(ir, &image).is_err());
        image.sites[factory_site].predicate_return = Some(returned);
        image.sites[prefix_site].callee = Callee::NativePrefix(NativePrefixSite {
            predicate: Some(RetainedPredicate {
                bound: 0,
                ..predicate
            }),
            ..native
        });
        assert!(verify::module(ir, &image).is_err());
    }
}
