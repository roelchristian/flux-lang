//! Prove empty operands or exact absent cells from authored literals,
//! immutable aliases, and checked named sequence or column factories.
use super::native_prefix::remaining_type;
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct TableOperands {
    values: HashSet<ExprId>,
    returns: HashMap<ExprId, TableOperandReturn>,
    sequence_counts: HashSet<ExprId>,
}

impl TableOperands {
    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.values.contains(&origin)
    }

    pub(super) fn returned(&self, origin: ExprId) -> Option<TableOperandReturn> {
        self.returns.get(&origin).copied()
    }

    pub(super) fn counts_sequence(&self, origin: ExprId) -> bool {
        self.sequence_counts.contains(&origin)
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
            if let Some(reads) = self.symbolic_value_reads.get(&id) {
                for &read in reads {
                    if let Some(count) = self.sequence_count(id, read) {
                        self.admitted.values.insert(read);
                        self.admitted.sequence_counts.insert(count);
                    }
                }
            }
            pending.extend(&value.dependencies);
        }
    }

    pub(super) fn finish(self) -> TableOperands {
        self.admitted
    }

    fn sequence_count(&self, producer: ExprId, read: ExprId) -> Option<ExprId> {
        let ty = &self.source.node(read).ty;
        if !matches!(ty, Type::Seq(_)) || !equivalent_type(&self.source.node(producer).ty, ty) {
            return None;
        }
        let count = ExprId(self.scopes.parents[read.0]?);
        super::super::NativeKernelSite::admit_layout_count(
            ExecutionIr::from_prepared(self.source),
            count,
            |operand| operand == read,
        )?;
        Some(count)
    }

    /// A separate reader can still require a concrete item type. The proved
    /// carrier and its exact length reads share the materializer evidence.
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
            ExprKind::Call(Target::Builtin(CoreOp::Take | CoreOp::Drop | CoreOp::Slice), args)
                if !absent && matches!(node.ty, Type::Seq(_)) =>
            {
                let input = *args.last()?;
                super::super::NativeKernelSite::admit_leaf(
                    ExecutionIr::from_prepared(source),
                    origin,
                )?;
                if !self.prove(input, kind, fuel) {
                    return None;
                }
                vec![input]
            }
            ExprKind::Call(Target::Builtin(CoreOp::Concat | CoreOp::Reverse), args)
                if !absent && matches!(node.ty, Type::Seq(_)) =>
            {
                super::super::NativeKernelSite::admit_leaf(
                    ExecutionIr::from_prepared(source),
                    origin,
                )?;
                self.children(args.iter().copied().map(|id| (id, &node.ty)), kind, fuel)?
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
            ExprKind::Propagate { boundary, result } => {
                let Type::Result(success, failure) = &source.node(*result).ty else {
                    return None;
                };
                let (target, error) =
                    fallible_boundary(source, self.fallible_value_owner(origin)?)?;
                if *boundary != target
                    || failure.as_ref() != error
                    || success.as_ref() != &node.ty
                    || !sequence_or_columns(success)
                    || !self.prove(*result, kind, fuel)
                {
                    return None;
                }
                vec![*result]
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
                if self.source.node(id).ty == Type::Never
                    && self
                        .fallible_value_owner(id)
                        .is_some_and(|owner| raises_to_fallible_boundary(self.source, id, owner))
                {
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

    /// Follow authored values and eager bindings within one lexical boundary.
    fn fallible_value_owner(&self, origin: ExprId) -> Option<ExprId> {
        let source = self.source;
        let mut child = origin;
        while let Some(parent) = self.scopes.parents[child.0].map(ExprId) {
            let owner = source.node(parent);
            let on_value_path = match &owner.kind {
                ExprKind::Fallible { steps, tail, .. } => {
                    let Type::Result(success, failure) = &owner.ty else {
                        return None;
                    };
                    return (block_value(steps, *tail, child)
                        && owner.lift_mode.is_none()
                        && sequence_or_columns(success)
                        && self.scopes.witnessed_native_operand(parent, failure))
                    .then_some(parent);
                }
                ExprKind::Block {
                    steps,
                    tail,
                    suspended: false,
                } => block_value(steps, *tail, child),
                ExprKind::Record(fields) => fields.iter().any(|(_, id)| *id == child),
                ExprKind::Cases {
                    branches,
                    otherwise,
                } => *otherwise == child || branches.iter().any(|(_, arm)| *arm == child),
                ExprKind::Match { arms, .. } => arms.iter().any(|arm| arm.body == child),
                ExprKind::Recover { arms, .. } => arms.iter().any(|arm| arm.body == child),
                _ => false,
            };
            if !on_value_path {
                return None;
            }
            child = parent;
        }
        None
    }
}

fn block_value(steps: &[Step], tail: Option<ExprId>, child: ExprId) -> bool {
    tail == Some(child)
        || steps.iter().any(|step| match step {
            Step::Define(def) => def.formals.is_empty() && def.body == child,
            Step::Evaluate {
                binding: Some(_),
                body,
            } => *body == child,
            Step::Evaluate { binding: None, .. } => false,
        })
}

fn fallible_boundary(
    source: &HirProgram,
    owner: ExprId,
) -> Option<(crate::hir::BoundaryId, &Type)> {
    let node = source.node(owner);
    let (ExprKind::Fallible { boundary, .. }, Type::Result(_, failure)) = (&node.kind, &node.ty)
    else {
        return None;
    };
    node.lift_mode
        .is_none()
        .then_some((*boundary, failure.as_ref()))
}

/// Every selected value path transfers to the same checked boundary. The
/// normal lowerer and verifier still check steps, predicates, and arm order.
pub(super) fn raises_to_fallible_boundary(
    source: &HirProgram,
    origin: ExprId,
    owner: ExprId,
) -> bool {
    let Some((boundary, failure)) = fallible_boundary(source, owner) else {
        return false;
    };
    let mut pending = vec![origin];
    while let Some(id) = pending.pop() {
        let node = source.node(id);
        if node.ty != Type::Never || node.lift_mode.is_some() {
            return false;
        }
        match &node.kind {
            ExprKind::Raise {
                boundary: target,
                payload,
            } if *target == boundary && &source.node(*payload).ty == failure => {}
            ExprKind::Block {
                suspended: false,
                tail: Some(tail),
                ..
            } => pending.push(*tail),
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                pending.push(*otherwise);
                pending.extend(branches.iter().map(|(_, arm)| *arm));
            }
            ExprKind::Match { arms, .. } if !arms.is_empty() => {
                pending.extend(arms.iter().map(|arm| arm.body));
            }
            _ => return false,
        }
    }
    true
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

    fn assert_ordinary_extension(text: &str) {
        use crate::hir::{KernelFamily, NativeKernelSite};

        let syntax = crate::parser::parse(text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let origin = ir
            .program()
            .arena
            .iter()
            .position(|node| {
                matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(CoreOp::Extend), _)
                )
            })
            .map(ExprId)
            .unwrap();
        assert!(!scopes(ir.program()).empty_extension_origin(origin));
        let mut image = lower::complete_startup(ir).expect("ordinary extension");
        verify::module(ir, &image).unwrap();
        let site = image
            .sites
            .iter_mut()
            .find(|site| {
                matches!(site.callee, Callee::Native(kernel)
                if kernel.origin == origin && kernel.family == KernelFamily::CollectionTemplate)
            })
            .expect("verified ordinary extension site");
        site.callee = Callee::Native(NativeKernelSite::admit_empty_extension(ir, origin).unwrap());
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn callback_return_supplies_row_evidence_without_bypassing_its_call() {
        let syntax = crate::parser::parse(
            r#"<< df
grow(build:() -> #.{id:z, | ~r}, other:() -> #.{id:z, | ~r}):#.{id:z,x:n, | ~r} :=
    df.extend .{x := [7n]} (@ build ())
first:() -> #.{note:s,id:z} := \unit -> #[.{note := "first", id := 1z}]
second:() -> #.{note:s,id:z} := \unit -> #[.{note := "second", id := 2z}]
kept := grow first second
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let grow = &source.groups[0][0];
        let (&tail, exclusions) = grow.scheme.row_lacks.iter().next().unwrap();
        assert_eq!(
            scopes(source).row_exclusions(grow.body, tail),
            Some(exclusions)
        );

        let mut image = lower::complete_startup(ir).expect("callback-driven extension");
        verify::module(ir, &image).unwrap();
        let kernel = ir.kernel_call(grow.body).unwrap();
        let callback = kernel.operands()[1];
        let ExprKind::Call(Target::Builtin(CoreOp::Apply), arguments) = &source.node(callback).kind
        else {
            panic!("expected an ordinary callback application");
        };
        assert!(image.code.iter().any(|located| {
            located.source == callback
                && matches!(&located.op, Instruction::Call { site, .. }
                    if matches!(image.sites[site.0 as usize].callee, Callee::Indirect))
        }));
        assert!(image.sites.iter().any(|site| {
            matches!(site.callee, Callee::Native(kernel)
                if kernel.origin == grow.body && kernel.family == crate::hir::KernelFamily::CollectionTemplate)
        }));

        let located = image
            .code
            .iter_mut()
            .find(|located| {
                located.source == arguments[0] && matches!(located.op, Instruction::Read { .. })
            })
            .unwrap();
        let Instruction::Read { binding, .. } = &mut located.op else {
            unreachable!()
        };
        assert_eq!(*binding, Binding::Formal(Reg(0)));
        *binding = Binding::Formal(Reg(1));
        assert!(verify::module(ir, &image).is_err());

        let mut forged = source.clone();
        let exclusions = forged.groups[0][0].scheme.row_lacks.get_mut(&tail).unwrap();
        assert!(exclusions.remove("x"));
        exclusions.insert("different".into());
        assert!(scopes(&forged).row_exclusions(grow.body, tail).is_none());
    }

    #[test]
    fn a_slice_of_an_opaque_sequence_uses_ordinary_extension() {
        let text = SOURCE.replace(
            "nil(unit:()):[~a] := []",
            "nil(unit:()):[~a] := df.take 0n (@ (\\values -> values) [])",
        );
        assert_ordinary_extension(&text);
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

        let unknown = text.replace("_ : []", "_ : df.take 0n (@ (\\values -> values) [])");
        assert_ordinary_extension(&unknown);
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

        let unknown = text.replace("_ : []", "_ : df.take 0n (@ (\\values -> values) [])");
        assert_ordinary_extension(&unknown);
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
            "? flag (^: 2n) (^: 3n)",
            "? flag (=>\n        code := 2n\n        ^: code\n    ) \
             (?= flag =>\n        1b : ^: 3n\n        _ : ^: 4n\n    )",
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
    fn fallible_operands_prove_the_exact_propagated_result() {
        for body in [
            "^? (earlier flag)",
            "held := earlier flag\n    alias := held\n    ^? alias",
            "rows := ^? (earlier flag)\n    rows",
        ] {
            let text = fallible_source(body).replace(
                "result(flag:b)",
                "earlier(flag:b):[~a]^n := ? flag (^1 []) (^0 2n)\nresult(flag:b)",
            );
            let syntax = crate::parser::parse(&text).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            let image = lower::complete_startup(ir).unwrap_or_else(|| panic!("{body}"));
            verify::module(ir, &image).unwrap();
            for def in ir.program().groups.iter().flatten().take(2) {
                assert!(image.sites.iter().any(|call| {
                    call.table_operand_return
                        == Some(TableOperandReturn {
                            origin: def.body,
                            kind: TableValueKind::Empty,
                        })
                }));
            }
        }
    }

    #[test]
    fn fallible_opaque_successes_use_ordinary_extension() {
        let propagated_opaque = fallible_source("^? (earlier flag)").replace(
            "result(flag:b)",
            "earlier(flag:b):[~a]^n := ? flag (^1 (df.take 0n (@ (\\values -> values) []))) (^0 2n)\nresult(flag:b)",
        );
        for text in [
            fallible_source("df.take 0n (@ (\\values -> values) [])"),
            fallible_source("df.take 0n (@ (\\values -> values) (? flag [] (^: 2n)))"),
            propagated_opaque,
        ] {
            assert_ordinary_extension(&text);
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
    fn fallible_operands_recheck_the_propagation_boundary() {
        let text = fallible_source("^? (earlier flag)").replace(
            "result(flag:b)",
            "earlier(flag:b):[~a]^n := ? flag (^1 []) (^0 2n)\nresult(flag:b)",
        );
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let producer = source.groups.iter().flatten().nth(1).unwrap();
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
        let mut forged = source.clone();
        let ExprKind::Fallible {
            tail: Some(tail), ..
        } = source.node(producer.body).kind
        else {
            panic!("expected checked fallible tail");
        };
        let ExprKind::Propagate { boundary, result } = source.node(tail).kind else {
            panic!("expected checked propagation");
        };
        assert!(scopes(source).table_operand_return(call).is_some());
        forged.arena[tail.0].kind = ExprKind::Propagate {
            boundary: crate::hir::BoundaryId(boundary.0 + 1),
            result,
        };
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
