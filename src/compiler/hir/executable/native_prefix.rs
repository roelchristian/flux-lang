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
}

impl NativePrefixSite {
    pub(crate) fn supports(operation: CoreOp) -> bool {
        matches!(
            operation,
            CoreOp::QueryLimit | CoreOp::CrossJoin | CoreOp::Extend | CoreOp::Take | CoreOp::Drop
        )
    }
}

pub(super) fn abstract_future_row(ty: &Type) -> bool {
    let Type::Fun(input, _) = ty else {
        return false;
    };
    matches!(input.as_ref(), Type::Table(row) if matches!(row.as_ref(), Type::Var(_)))
        || matches!(input.query_row(), Some(Type::Var(_)))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NativeValue {
    Template(ExprId),
    Prefix(ExprId),
    Aggregate,
}

#[derive(Default)]
pub(super) struct NativePrefixes {
    values: HashMap<ExprId, NativeValue>,
    sites: HashMap<ExprId, NativePrefixSite>,
}

impl NativePrefixes {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        generalized_values: &HashSet<ExprId>,
    ) -> Self {
        if !scopes.native_templates().any(|id| {
            matches!(source.node(id).kind, ExprKind::Reference(Target::Builtin(operation))
                if NativePrefixSite::supports(operation))
        }) {
            return Self::default();
        }
        let mut planner = Planner {
            source,
            bindings,
            scopes,
            generalized_values,
            prefixes: Self::default(),
            visited: HashSet::new(),
        };
        for id in (0..source.arena.len()).map(ExprId) {
            planner.value(id, 32);
        }
        planner.prefixes
    }

    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.values.contains_key(&origin)
    }

    pub(super) fn site(&self, origin: ExprId) -> Option<NativePrefixSite> {
        self.sites.get(&origin).copied()
    }

    pub(super) fn prefix_template(&self, origin: ExprId) -> Option<ExprId> {
        let NativeValue::Prefix(template) = self.values.get(&origin)? else {
            return None;
        };
        Some(*template)
    }

    /// The remaining native formal can establish the annotation's exclusions
    /// when called. This check grants no row evidence to the factory.
    pub(super) fn checked_return(&self, source: &HirProgram, def: &Definition) -> bool {
        if self.prefix_template(def.body).is_none() || def.formals.is_empty() {
            return false;
        }
        let Some(remaining) = remaining_type(&def.scheme.ty, def.formals.len()) else {
            return false;
        };
        remaining == &source.node(def.body).ty
            && checked_row_scheme(&def.scheme.ty, Some(&def.scheme), def.formals.len() + 1)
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
        if !matches!(value, NativeValue::Template(_)) && self.generalized_values.contains(&origin) {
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
        match &node.kind {
            ExprKind::Reference(Target::Builtin(operation))
                if NativePrefixSite::supports(*operation)
                    && self.scopes.native_template(origin) =>
            {
                Some(NativeValue::Template(origin))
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
            ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                let &[callee, operand] = args.as_slice() else {
                    return None;
                };
                let NativeValue::Template(template) = self.value(callee, remaining)? else {
                    return None;
                };
                let site = self.application(origin, template, callee, operand)?;
                self.prefixes.sites.insert(origin, site);
                Some(NativeValue::Prefix(template))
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
        template: ExprId,
        callee: ExprId,
        operand: ExprId,
    ) -> Option<NativePrefixSite> {
        let source = self.source;
        let template_node = source.node(template);
        let ExprKind::Reference(Target::Builtin(operation)) = template_node.kind else {
            return None;
        };
        let spec = crate::builtins::for_operation(operation)?;
        let application = source.node(origin);
        let signature = &source.node(callee).ty;
        let Type::Fun(input, output) = signature else {
            return None;
        };
        (NativePrefixSite::supports(operation)
            && spec.arity == 2
            && application.lift_mode.is_none()
            && application.callee_type.is_none()
            && matches!(&application.evidence, Some(Operation::Builtin(name)) if name == "@")
            && application.table_schema == source.instance_schema(&application.ty)
            && matches!(output.as_ref(), Type::Fun(_, _))
            && (has_residual_row(output) || abstract_future_row(output))
            && equivalent_type(input, &source.node(operand).ty)
            && self.scopes.witnessed_native_operand(operand, input)
            && equivalent_type(output, &application.ty)
            && signature_instance_in(Some(source), &template_node.ty, signature))
        .then_some(NativePrefixSite {
            origin,
            template,
            operation,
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
                has_prefix |= !matches!(self.value(id, remaining)?, NativeValue::Template(_));
            }
        }
        has_prefix.then_some(NativeValue::Aggregate)
    }
}

fn remaining_type(mut signature: &Type, arity: usize) -> Option<&Type> {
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
}
