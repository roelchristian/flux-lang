//! Prove empty operands or exact absent cells from authored literals,
//! immutable aliases, and checked named sequence or column factories.
use super::native_prefix::remaining_type;
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct TableOperands {
    values: HashSet<ExprId>,
    returns: HashMap<ExprId, TableOperandReturn>,
}

impl TableOperands {
    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.values.contains(&origin)
    }

    pub(super) fn returned(&self, origin: ExprId) -> Option<TableOperandReturn> {
        self.returns.get(&origin).copied()
    }
}

struct OperandValue {
    dependencies: Vec<ExprId>,
    producer: Option<ExprId>,
}

pub(super) struct TableOperandProof<'a> {
    source: &'a HirProgram,
    bindings: &'a captura::CapturaBindings,
    scopes: &'a evidence_scope::EvidenceScopes,
    symbolic_value_reads: &'a HashMap<ExprId, Vec<ExprId>>,
    definitions: HashMap<ExprId, &'a Definition>,
    checked: HashMap<(ExprId, TableValueKind), Option<OperandValue>>,
    admitted: TableOperands,
}

impl<'a> TableOperandProof<'a> {
    pub(super) fn new(
        source: &'a HirProgram,
        bindings: &'a captura::CapturaBindings,
        scopes: &'a evidence_scope::EvidenceScopes,
        definitions: &[&'a Definition],
        symbolic_value_reads: &'a HashMap<ExprId, Vec<ExprId>>,
    ) -> Self {
        Self {
            source,
            bindings,
            scopes,
            symbolic_value_reads,
            definitions: definitions.iter().map(|&def| (def.body, def)).collect(),
            checked: HashMap::new(),
            admitted: TableOperands::default(),
        }
    }

    pub(super) fn prove_operand(&mut self, origin: ExprId, kind: TableValueKind) -> bool {
        self.prove(origin, kind, 32)
    }

    /// Retain only the symbolic values an admitted table kernel actually
    /// evaluates; a standalone call gains no new return authority.
    pub(super) fn admit(&mut self, origin: ExprId, kind: TableValueKind) {
        let mut pending = vec![origin];
        while let Some(id) = pending.pop() {
            let Some(Some(value)) = self.checked.get(&(id, kind)) else {
                continue;
            };
            if !self.admitted.values.insert(id) {
                continue;
            }
            if let Some(producer) = value.producer {
                self.admitted.returns.insert(
                    id,
                    TableOperandReturn {
                        origin: producer,
                        kind,
                    },
                );
            }
            pending.extend(&value.dependencies);
        }
    }

    pub(super) fn finish(self) -> TableOperands {
        self.admitted
    }

    /// Another reader of one of the symbolic operands can still require a
    /// concrete type. Only the proved materializer reads waive that need.
    pub(super) fn protects_symbolic_uses(&self, origin: ExprId, kind: TableValueKind) -> bool {
        let mut checked = HashSet::new();
        let mut pending = vec![origin];
        while let Some(id) = pending.pop() {
            if !checked.insert(id) {
                continue;
            }
            let Some(Some(proof)) = self.checked.get(&(id, kind)) else {
                return false;
            };
            if self.symbolic_value_reads.get(&id).is_some_and(|reads| {
                reads.iter().any(|&read| {
                    !self.admitted.retains(read)
                        && !self
                            .scopes
                            .witnessed_native_operand(read, &self.source.node(read).ty)
                })
            }) {
                return false;
            }
            pending.extend(&proof.dependencies);
        }
        true
    }

    fn prove(&mut self, origin: ExprId, kind: TableValueKind, fuel: u8) -> bool {
        let Some(fuel) = fuel.checked_sub(1) else {
            return false;
        };
        let key = (origin, kind);
        if let Some(proof) = self.checked.get(&key) {
            return proof.is_some();
        }
        self.checked.insert(key, None);
        let proof = self.derive(origin, kind, fuel);
        let valid = proof.is_some();
        self.checked.insert(key, proof);
        valid
    }

    fn derive(&mut self, origin: ExprId, kind: TableValueKind, fuel: u8) -> Option<OperandValue> {
        let source = self.source;
        let node = source.node(origin);
        let absent = kind == TableValueKind::AbsentOptionals;
        if node.lift_mode.is_some()
            || if absent {
                node.ty.find_map(Type::variable_id).is_none()
            } else {
                !table_operand_shape(&node.ty)
            }
        {
            return None;
        }
        let mut producer = None;
        let dependencies = match &node.kind {
            ExprKind::Call(
                Target::Builtin(op @ (CoreOp::ResultSuccess | CoreOp::ResultFailure)),
                args,
            ) => {
                let (Type::Result(success, failure), [payload]) = (&node.ty, args.as_slice())
                else {
                    return None;
                };
                if !sequence_or_columns(success)
                    || !self.scopes.witnessed_native_operand(origin, failure)
                {
                    return None;
                }
                super::super::NativeKernelSite::admit_generic_value_transport(
                    ExecutionIr::from_prepared(source),
                    origin,
                )?;
                if *op == CoreOp::ResultSuccess {
                    if !self.prove(*payload, kind, fuel) {
                        return None;
                    }
                    vec![*payload]
                } else {
                    Vec::new()
                }
            }
            ExprKind::Call(Target::Builtin(CoreOp::Absent), _)
                if absent && matches!(node.ty, Type::Optional(_)) =>
            {
                super::super::NativeKernelSite::admit_generic_value_transport(
                    ExecutionIr::from_prepared(source),
                    origin,
                )?;
                Vec::new()
            }
            ExprKind::Sequence(items) => {
                let Type::Seq(item) = &node.ty else {
                    return None;
                };
                if items.is_empty() != (kind == TableValueKind::Empty) {
                    return None;
                }
                self.children(
                    items.iter().copied().map(|id| (id, item.as_ref())),
                    kind,
                    fuel,
                )?
            }
            ExprKind::Tuple(items) if absent => {
                let Type::Tuple(types) = &node.ty else {
                    return None;
                };
                if items.len() != types.len() {
                    return None;
                }
                self.children(items.iter().copied().zip(types), kind, fuel)?
            }
            ExprKind::Record(fields) => {
                let Type::Record(row) = &node.ty else {
                    return None;
                };
                let labels: HashSet<_> = fields.iter().map(|(name, _)| name).collect();
                if row.tail.is_some()
                    || labels.len() != fields.len()
                    || fields.len() != row.fields.len()
                {
                    return None;
                }
                let mut children = Vec::new();
                for (field, id) in fields {
                    let (_, ty) = row.fields.iter().find(|(name, _)| name == field.as_ref())?;
                    children.push((*id, ty));
                }
                self.children(children.into_iter(), kind, fuel)?
            }
            ExprKind::Load(symbol) => {
                let body = self.bindings.immutable_value(*symbol)?;
                if !signature_instance_in(Some(source), &source.node(body).ty, &node.ty)
                    || !self.prove(body, kind, fuel)
                {
                    return None;
                }
                vec![body]
            }
            ExprKind::Block {
                suspended: false,
                tail: Some(tail),
                ..
            } => {
                if !equivalent_type(&source.node(*tail).ty, &node.ty)
                    || !self.prove(*tail, kind, fuel)
                {
                    return None;
                }
                vec![*tail]
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => self.children(
                branches
                    .iter()
                    .map(|(_, arm)| (*arm, &node.ty))
                    .chain(std::iter::once((*otherwise, &node.ty))),
                kind,
                fuel,
            )?,
            ExprKind::Match { arms, .. } => {
                self.children(arms.iter().map(|arm| (arm.body, &node.ty)), kind, fuel)?
            }
            ExprKind::Fallible {
                tail: Some(tail), ..
            } => {
                let Type::Result(success, failure) = &node.ty else {
                    return None;
                };
                if !sequence_or_columns(success)
                    || !self.scopes.witnessed_native_operand(origin, failure)
                {
                    return None;
                }
                self.children(std::iter::once((*tail, success.as_ref())), kind, fuel)?
            }
            ExprKind::Recover { result, arms } => {
                let Type::Result(success, _) = &source.node(*result).ty else {
                    return None;
                };
                if !sequence_or_columns(success)
                    || !equivalent_type(success, &node.ty)
                    || !self.prove(*result, kind, fuel)
                {
                    return None;
                }
                let mut dependencies =
                    self.children(arms.iter().map(|arm| (arm.body, &node.ty)), kind, fuel)?;
                dependencies.push(*result);
                dependencies
            }
            ExprKind::Call(Target::Symbol(symbol), args) => {
                if !table_operand_shape(&node.ty) {
                    return None;
                }
                let body = self.bindings.callable_body(*symbol)?;
                let def = *self.definitions.get(&body)?;
                if def.formals.is_empty()
                    || def.formals.len() != args.len()
                    || !def.scheme.constraints.is_empty()
                    || !def.scheme.row_lacks.is_empty()
                    || source.shape_contracts(*symbol).is_some()
                    || !equivalent_type(
                        remaining_type(&def.scheme.ty, args.len())?,
                        &source.node(body).ty,
                    )
                    || !checked_arguments(source, self.scopes, origin, &def.scheme.ty, args)
                    || !self.prove(body, kind, fuel)
                {
                    return None;
                }
                producer = Some(body);
                vec![body]
            }
            _ => return None,
        };
        Some(OperandValue {
            dependencies,
            producer,
        })
    }

    fn children(
        &mut self,
        children: impl Iterator<Item = (ExprId, &'a Type)>,
        kind: TableValueKind,
        fuel: u8,
    ) -> Option<Vec<ExprId>> {
        let mut dependencies = Vec::new();
        for (id, expected) in children {
            if !equivalent_type(expected, &self.source.node(id).ty) {
                if self.raises_from_fallible_tail(id) {
                    continue;
                }
                return None;
            }
            if kind == TableValueKind::Empty || expected.find_map(Type::variable_id).is_some() {
                if !self.prove(id, kind, fuel) {
                    return None;
                }
                dependencies.push(id);
            }
        }
        Some(dependencies)
    }

    /// A raise on the authored tail's value path contributes no successful
    /// payload. The ordinary control verifier still checks and runs its edge.
    fn raises_from_fallible_tail(&self, origin: ExprId) -> bool {
        let source = self.source;
        let raise = source.node(origin);
        let ExprKind::Raise { boundary, payload } = &raise.kind else {
            return false;
        };
        if raise.ty != Type::Never || raise.lift_mode.is_some() {
            return false;
        }

        let mut child = origin;
        while let Some(parent) = self.scopes.parents[child.0].map(ExprId) {
            let owner = source.node(parent);
            let on_value_path = match &owner.kind {
                ExprKind::Fallible {
                    boundary: target,
                    tail: Some(tail),
                    ..
                } => {
                    let Type::Result(success, failure) = &owner.ty else {
                        return false;
                    };
                    return *tail == child
                        && target == boundary
                        && owner.lift_mode.is_none()
                        && sequence_or_columns(success)
                        && failure.as_ref() == &source.node(*payload).ty
                        && self.scopes.witnessed_native_operand(parent, failure);
                }
                ExprKind::Block {
                    suspended: false,
                    tail: Some(tail),
                    ..
                } => *tail == child,
                ExprKind::Cases {
                    branches,
                    otherwise,
                } => *otherwise == child || branches.iter().any(|(_, arm)| *arm == child),
                ExprKind::Match { arms, .. } => arms.iter().any(|arm| arm.body == child),
                ExprKind::Recover { arms, .. } => arms.iter().any(|arm| arm.body == child),
                _ => false,
            };
            if !on_value_path {
                return false;
            }
            child = parent;
        }
        false
    }
}

fn table_operand_shape(ty: &Type) -> bool {
    match ty {
        Type::Result(success, _) => sequence_or_columns(success),
        _ => sequence_or_columns(ty),
    }
}

fn sequence_or_columns(ty: &Type) -> bool {
    match ty {
        Type::Seq(_) => true,
        Type::Record(row) => {
            row.tail.is_none()
                && !row.fields.is_empty()
                && row.fields.iter().all(|(_, ty)| matches!(ty, Type::Seq(_)))
        }
        _ => false,
    }
}

pub(super) fn checked_arguments(
    source: &HirProgram,
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    declared: &Type,
    args: &[ExprId],
) -> bool {
    checked_arguments_with(source, origin, declared, args, |_, argument| {
        scopes.witnessed_native_operand(origin, &source.node(argument).ty)
    })
}

pub(super) fn checked_arguments_with(
    source: &HirProgram,
    origin: ExprId,
    mut declared: &Type,
    args: &[ExprId],
    mut permits: impl FnMut(&Type, ExprId) -> bool,
) -> bool {
    let node = source.node(origin);
    let mut signature = node.callee_type.as_ref().unwrap_or(declared);
    if node.lift_mode.is_some() || !signature_instance_in(Some(source), declared, signature) {
        return false;
    }
    for &argument in args {
        let (Type::Fun(formal, declared_result), Type::Fun(input, result)) = (declared, signature)
        else {
            return false;
        };
        if !equivalent_type(input, &source.node(argument).ty) || !permits(formal, argument) {
            return false;
        }
        declared = declared_result;
        signature = result;
    }
    equivalent_type(signature, &node.ty)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"<< df
nil(unit:()):[~a] := []
other(unit:()):[~a] := []
columns(unit:()):.{x:[~a],y:[~b]} :=
    =>
        left := nil ()
        .{y := nil (), x := left}
grow(rows:#.{id:z, | ~r}):#.{id:z,x:~a,y:~b, | ~r} := df.extend (columns ()) rows
empty:#.{flag:b,id:z} := #[]
kept := grow empty
"#;

    fn scopes(source: &HirProgram) -> evidence_scope::EvidenceScopes {
        evidence_scope::EvidenceScopes::derive(source, &captura::CapturaBindings::new(source, true))
            .unwrap()
    }

    #[test]
    fn nil_and_record_returns_require_the_exact_consumed_producer() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let nil = definitions[0].body;
        let other = definitions[1].body;
        let columns = definitions[2].body;
        let grow = definitions[3].body;
        let proof = scopes(source);
        assert!(proof.empty_extension_origin(grow));
        let mut image = lower::complete_startup(ir).expect("certified named empty producers");
        verify::module(ir, &image).unwrap();
        let empty_return = |origin| {
            Some(TableOperandReturn {
                origin,
                kind: TableValueKind::Empty,
            })
        };
        assert!(image
            .sites
            .iter()
            .any(|site| site.table_operand_return == empty_return(columns)));
        let slot = image
            .sites
            .iter()
            .position(|site| site.table_operand_return == empty_return(nil))
            .unwrap();
        for forged in [None, empty_return(other)] {
            image.sites[slot].table_operand_return = forged;
            assert!(verify::module(ir, &image).is_err());
        }
    }

    #[test]
    fn a_known_empty_at_runtime_operation_is_not_a_literal_producer() {
        let text = SOURCE.replace(
            "nil(unit:()):[~a] := []",
            "nil(unit:()):[~a] := df.take 0n []",
        );
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let grow = source.groups.iter().flatten().nth(3).unwrap().body;
        assert!(!scopes(source).empty_extension_origin(grow));
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }

    #[test]
    fn selected_empty_operands_require_each_possible_result_to_be_proved() {
        let text = SOURCE.replace(
            "nil(unit:()):[~a] := []",
            "nil(unit:()):[~a] := ? =>\n    1b : []\n    _ : []",
        );
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("empty producers on both paths");
        verify::module(ir, &image).unwrap();

        let unknown = text.replace("_ : []", "_ : df.take 0n []");
        let syntax = crate::parser::parse(&unknown).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }

    #[test]
    fn recovered_empty_operands_require_the_checked_result_producer_and_handlers() {
        let text = SOURCE.replace(
            "nil(unit:()):[~a] := []",
            "result(unit:()):[~a]^n := ? 0b (^1 []) (^0 2n)\n\
             nil(unit:()):[~a] := ^= (result ()) =>\n    _ : []",
        );
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let result = ir.program().groups.iter().flatten().next().unwrap().body;
        assert!(matches!(ir.program().node(result).ty, Type::Result(..)));
        let mut image = lower::complete_startup(ir).expect("checked constructors and handler");
        verify::module(ir, &image).unwrap();
        let returned = image
            .sites
            .iter_mut()
            .filter_map(|call| call.table_operand_return.as_mut())
            .find(|returned| returned.origin == result)
            .unwrap();
        assert_eq!(returned.kind, TableValueKind::Empty);
        returned.kind = TableValueKind::AbsentOptionals;
        assert!(verify::module(ir, &image).is_err());

        let unknown = text.replace("_ : []", "_ : df.take 0n []");
        let syntax = crate::parser::parse(&unknown).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }

    fn fallible_source(body: &str) -> String {
        SOURCE.replace(
            "nil(unit:()):[~a] := []",
            &format!(
                "result(flag:b):[~a]^n := ^ =>\n    {body}\n\
                 nil(unit:()):[~a] := ^= (result 1b) =>\n    _ : []"
            ),
        )
    }

    #[test]
    fn fallible_empty_operands_prove_success_paths_and_local_raises() {
        for body in [
            "[]",
            "? flag [] (^: 2n)",
            "checked := ? flag () (^: 2n)\n    []",
            "^: 2n",
        ] {
            let text = fallible_source(body);
            let syntax = crate::parser::parse(&text).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            let producer = ir.program().groups.iter().flatten().next().unwrap().body;
            let image = lower::complete_startup(ir).unwrap_or_else(|| panic!("{body}"));
            verify::module(ir, &image).unwrap();
            assert!(image.sites.iter().any(|call| {
                call.table_operand_return
                    == Some(TableOperandReturn {
                        origin: producer,
                        kind: TableValueKind::Empty,
                    })
            }));
        }
    }

    #[test]
    fn fallible_operands_decline_opaque_and_propagated_successes() {
        let propagated = fallible_source("^? (earlier flag)").replace(
            "result(flag:b)",
            "earlier(flag:b):[~a]^n := ? flag (^1 []) (^0 2n)\nresult(flag:b)",
        );
        for text in [
            fallible_source("df.take 0n []"),
            fallible_source("df.take 0n (? flag [] (^: 2n))"),
            propagated,
        ] {
            let syntax = crate::parser::parse(&text).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            assert!(lower::complete_startup(prepared.execution_ir()).is_none());
        }
    }

    #[test]
    fn fallible_operands_recheck_the_lexical_raise_and_error_type() {
        let text = fallible_source("? flag [] (^: 2n)");
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let producer = source.groups.iter().flatten().next().unwrap();
        let call = ExprId(
            source
                .arena
                .iter()
                .position(|node| {
                    matches!(&node.kind, ExprKind::Call(Target::Symbol(symbol), _)
                        if *symbol == producer.symbol)
                })
                .unwrap(),
        );
        let (raise, boundary, payload) = source
            .arena
            .iter()
            .enumerate()
            .find_map(|(index, node)| match node.kind {
                ExprKind::Raise { boundary, payload } => Some((index, boundary, payload)),
                _ => None,
            })
            .unwrap();
        assert!(scopes(source).table_operand_return(call).is_some());

        let mut forged = source.clone();
        forged.arena[raise].kind = ExprKind::Raise {
            boundary: crate::hir::BoundaryId(boundary.0 + 1),
            payload,
        };
        assert!(scopes(&forged).table_operand_return(call).is_none());

        let mut forged = source.clone();
        forged.arena[payload.0].ty = Type::Prim(Prim::B);
        assert!(scopes(&forged).table_operand_return(call).is_none());
    }

    #[test]
    fn contextual_closure_result_can_close_the_empty_column_type() {
        let syntax = crate::parser::parse(
            r#"<< df
grow(rows:#.{id:z, | ~r}):() -> #.{id:z,x:~a, | ~r} :=
    \unit -> df.extend .{x := []} rows
empty:#.{flag:b,id:z} := #[]
kept:#.{flag:b,id:z,x:n} := @ (grow empty) ()
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let factory = source.groups.iter().flatten().next().unwrap().body;
        let ExprKind::Closure { body, .. } = source.node(factory).kind else {
            unreachable!();
        };
        assert!(scopes(source).empty_extension_origin(body));
        let image = lower::complete_startup(ir).expect("fully checked contextual closure result");
        verify::module(ir, &image).unwrap();
    }
}
