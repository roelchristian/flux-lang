//! Exact, callback-free numeric data recipes for explicit VM startup.
//! The certificate identifies source sites and earlier publications; it does
//! not contain values, pre-evaluate rank/volume, or authorize a fused path.
use super::{
    ExecutionIr, ExprId, ExprKind, Install, LayoutId, NativeKernelSite, Origin, Startup, Type,
};
use crate::{
    builtins::{self, Availability, Effect},
    core::{operation::Operation, semantics::CallbackBehavior},
    hir::{CoreOp, DirectSlot, KernelFamily, LexicalSlots, LiftMode, Target},
    resolve::SymbolId,
    types::Prim,
};
use std::{collections::HashMap, rc::Rc};

const MAX_SITES: usize = 64;
const MAX_READS: usize = 256;
const MAX_VISITS: usize = 4096;
const MAX_RECIPE_DEPTH: usize = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Natural,
    Integer,
    Shape,
    Range,
    IntegralArray,
    RealArray,
    BoolArray,
}

impl Kind {
    fn of_type(ty: &Type) -> Option<Self> {
        match ty {
            Type::Prim(Prim::N) => Some(Self::Natural),
            Type::Prim(Prim::Z) => Some(Self::Integer),
            Type::Seq(item) if **item == Type::Prim(Prim::N) => Some(Self::Shape),
            Type::Seq(item) if **item == Type::Prim(Prim::Z) => Some(Self::Range),
            _ => match ty.array_element() {
                Some(Type::Prim(Prim::Z)) => Some(Self::IntegralArray),
                Some(Type::Prim(Prim::R)) => Some(Self::RealArray),
                Some(Type::Prim(Prim::B)) => Some(Self::BoolArray),
                _ => None,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Publication {
    slot: usize,
    owner: Origin,
    body: ExprId,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Read {
    owner: Origin,
    expression: ExprId,
    symbol: SymbolId,
    publication: Publication,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Site {
    owner: Origin,
    kernel: NativeKernelSite,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MatrixCall {
    owner: Origin,
    expression: ExprId,
    wrapper: Origin,
    body: ExprId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in super::super) struct DataStartup(Rc<Recipe>);

#[derive(Debug, Eq, PartialEq)]
struct Recipe {
    sites: Box<[Site]>,
    reads: Box<[Read]>,
    matrix_calls: Box<[MatrixCall]>,
}

struct Discover<'a, 'schedule> {
    ir: ExecutionIr<'a>,
    slots: Rc<LexicalSlots>,
    schedule: &'schedule Startup,
    published: HashMap<SymbolId, Publication>,
    sites: Vec<Site>,
    reads: Vec<Read>,
    matrix_calls: Vec<MatrixCall>,
    visits: usize,
}

impl DataStartup {
    pub(in super::super) fn derive(ir: ExecutionIr<'_>) -> Option<Self> {
        let program = ir.program();
        if !program.arena.iter().any(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ToReal), _)
            ) && node.lift_mode == Some(LiftMode::LeftArray)
        }) {
            return None;
        }
        let schedule = Startup::lower(ir)?;
        schedule.verify(ir).ok()?;
        let mut scan = Discover {
            ir,
            slots: program.lexical_slots()?,
            schedule: &schedule,
            published: HashMap::new(),
            sites: Vec::new(),
            reads: Vec::new(),
            matrix_calls: Vec::new(),
            visits: 0,
        };
        for (slot, binding) in schedule.bindings.iter().enumerate() {
            if binding.install != Install::Initializer {
                continue;
            }
            let owner = Origin::Initializer {
                group: binding.group,
                slot: binding.position,
            };
            let def = owner.definition(program)?;
            let body = def.body;
            if !def.scheme.vars.is_empty()
                || !def.scheme.constraints.is_empty()
                || !def.scheme.row_lacks.is_empty()
                || def.scheme.ty != program.node(body).ty
            {
                continue;
            }
            let Some(kind) = Kind::of_type(&def.scheme.ty) else {
                continue;
            };
            let (sites, reads, calls) =
                (scan.sites.len(), scan.reads.len(), scan.matrix_calls.len());
            if scan.expr(owner, slot, body, kind, 0).is_some() {
                scan.published.insert(
                    def.symbol,
                    Publication {
                        slot,
                        owner,
                        body,
                        kind,
                    },
                );
            } else {
                scan.sites.truncate(sites);
                scan.reads.truncate(reads);
                scan.matrix_calls.truncate(calls);
            }
            // Leave the entire extended lane unselected on proof exhaustion.
            if scan.visits > MAX_VISITS || scan.over_limit() {
                return None;
            }
        }
        if !scan
            .sites
            .iter()
            .any(|site| site.kernel.operation == CoreOp::ToReal)
        {
            return None;
        }
        Some(Self(Rc::new(Recipe {
            sites: scan.sites.into_boxed_slice(),
            reads: scan.reads.into_boxed_slice(),
            matrix_calls: scan.matrix_calls.into_boxed_slice(),
        })))
    }

    /// Both authored loads carry the same exact prior publication, not
    /// merely an equal type or a root symbol that could still be unready.
    pub(super) fn same_ready_real_publication(
        &self,
        owner: Origin,
        left: ExprId,
        right: ExprId,
    ) -> Option<SymbolId> {
        if left == right {
            return None;
        }
        let read = |id| {
            self.0
                .reads
                .iter()
                .find(|read| read.owner == owner && read.expression == id)
        };
        let (left, right) = (read(left)?, read(right)?);
        (left.symbol == right.symbol
            && left.publication == right.publication
            && left.publication.kind == Kind::RealArray)
            .then_some(left.symbol)
    }

    pub(in super::super) fn kernel(&self, owner: Origin, id: ExprId) -> Option<NativeKernelSite> {
        self.0
            .sites
            .iter()
            .find(|site| site.owner == owner && site.kernel.origin == id)
            .map(|site| site.kernel)
    }
}

impl Discover<'_, '_> {
    fn over_limit(&self) -> bool {
        self.sites.len() + self.matrix_calls.len() > MAX_SITES || self.reads.len() > MAX_READS
    }

    fn expr(
        &mut self,
        owner: Origin,
        slot: usize,
        id: ExprId,
        expect: Kind,
        depth: usize,
    ) -> Option<()> {
        self.visits += 1;
        if self.visits > MAX_VISITS || depth >= MAX_RECIPE_DEPTH {
            return None;
        }
        let node = self.ir.program().node(id);
        if Kind::of_type(&node.ty) != Some(expect) {
            return None;
        }
        if let ExprKind::Load(symbol) = node.kind {
            let publication = *self.published.get(&symbol)?;
            let expected = self.slots.binding(symbol)?;
            if publication.kind != expect
                || expected.layout != LayoutId::ROOT
                || expected.index != publication.slot
                || publication.slot >= slot
                || self.slots.read(id) != Some(DirectSlot::Root(expected.index))
                || self.ir.program().node(publication.body).ty != node.ty
            {
                return None;
            }
            self.reads.push(Read {
                owner,
                expression: id,
                symbol,
                publication,
            });
            return Some(());
        }
        match (expect, &node.kind) {
            (Kind::Integer | Kind::Natural, ExprKind::Literal(_)) => Some(()),
            (Kind::Shape, ExprKind::Sequence(dims)) => {
                for &dim in dims {
                    self.expr(owner, slot, dim, Kind::Natural, depth + 1)?;
                }
                Some(())
            }
            (Kind::Range, _) => {
                let [lo, hi] = self.site::<2>(owner, id, CoreOp::Range, None)?;
                self.expr(owner, slot, lo, Kind::Integer, depth + 1)?;
                self.expr(owner, slot, hi, Kind::Integer, depth + 1)
            }
            (Kind::IntegralArray, _) => {
                let [shape, items] = self.site::<2>(owner, id, CoreOp::ArrayForm, None)?;
                self.expr(owner, slot, shape, Kind::Shape, depth + 1)?;
                self.expr(owner, slot, items, Kind::Range, depth + 1)
            }
            (Kind::RealArray, ExprKind::Call(Target::Builtin(CoreOp::ToReal), _)) => {
                let [array] =
                    self.site::<1>(owner, id, CoreOp::ToReal, Some(LiftMode::LeftArray))?;
                self.expr(owner, slot, array, Kind::IntegralArray, depth + 1)
            }
            (Kind::RealArray, ExprKind::Call(Target::Builtin(CoreOp::Negate), _)) => {
                let [array] =
                    self.site::<1>(owner, id, CoreOp::Negate, Some(LiftMode::LeftArray))?;
                self.expr(owner, slot, array, Kind::RealArray, depth + 1)
            }
            (
                Kind::RealArray,
                ExprKind::Call(Target::Builtin(op @ (CoreOp::Add | CoreOp::Mul)), _),
            ) => {
                let [array, constant] =
                    self.site::<2>(owner, id, *op, Some(LiftMode::LeftArray))?;
                let scalar = self.ir.program().node(constant);
                if scalar.ty != Type::Prim(Prim::R) || !matches!(scalar.kind, ExprKind::Literal(_))
                {
                    return None;
                }
                // A scalar literal is not a supplier, nor a new startup recipe.
                self.expr(owner, slot, array, Kind::RealArray, depth + 1)
            }
            (Kind::BoolArray, ExprKind::Call(Target::Builtin(CoreOp::Le), _)) => {
                let [left, right] =
                    self.site::<2>(owner, id, CoreOp::Le, Some(LiftMode::ArrayPair))?;
                self.expr(owner, slot, left, Kind::RealArray, depth + 1)?;
                self.expr(owner, slot, right, Kind::RealArray, depth + 1)
            }
            (Kind::RealArray, ExprKind::Call(Target::Symbol(symbol), args)) => {
                let &[left, right] = args.as_slice() else {
                    return None;
                };
                let p = self.ir.program();
                let ExprKind::Load(source) = p.node(left).kind else {
                    return None;
                };
                if owner.definition(p)?.body != id
                    || node.lift_mode.is_some()
                    || node.table_schema.is_some()
                    || node.evidence.is_some()
                {
                    return None;
                }
                let wrapper = self.matrix_wrapper(slot, *symbol)?;
                let def = wrapper.definition(p)?;
                if node
                    .callee_type
                    .as_ref()
                    .is_some_and(|ty| ty != &def.scheme.ty)
                {
                    return None;
                }
                self.expr(owner, slot, left, Kind::RealArray, depth + 1)?;
                let [input] = self.site::<1>(owner, right, CoreOp::Transpose, None)?;
                if Kind::of_type(&p.node(right).ty) != Some(Kind::RealArray)
                    || !matches!(p.node(input).kind, ExprKind::Load(symbol) if symbol == source)
                {
                    return None;
                }
                self.expr(owner, slot, input, Kind::RealArray, depth + 2)?;
                self.matrix_calls.push(MatrixCall {
                    owner,
                    expression: id,
                    wrapper,
                    body: def.body,
                });
                Some(())
            }
            _ => None,
        }
    }

    /// Only a prior installed, closed real binary wrapper whose whole body
    /// is the ordinary multiplication of its two independently admitted
    /// formal slots, in order. This does not admit an arbitrary eager call.
    fn matrix_wrapper(&self, here: usize, symbol: SymbolId) -> Option<Origin> {
        let p = self.ir.program();
        let slot = self.slots.binding(symbol)?;
        let binding = self.schedule.bindings.get(slot.index)?;
        if slot.layout != LayoutId::ROOT
            || slot.index >= here
            || binding.install != Install::GroupCallable
        {
            return None;
        }
        let origin = Origin::Named {
            group: binding.group,
            slot: binding.position,
        };
        let def = origin.definition(p)?;
        let Type::Fun(left, next) = &def.scheme.ty else {
            return None;
        };
        let Type::Fun(right, output) = next.as_ref() else {
            return None;
        };
        let call = self.ir.kernel_call(def.body)?;
        let [a, b] = call.operands() else {
            return None;
        };
        let layout = self.slots.entry(def.body)?;
        let native = NativeKernelSite::admit(self.ir, def.body)?;
        if def.symbol != symbol
            || def.formals.len() != 2
            || !def.scheme.vars.is_empty()
            || !def.scheme.constraints.is_empty()
            || !def.scheme.row_lacks.is_empty()
            || p.shape_contracts(symbol).is_some()
            || p.action_effect_contracts().contains_key(&symbol)
            || [left.as_ref(), right.as_ref(), output.as_ref()]
                .into_iter()
                .any(|ty| Kind::of_type(ty) != Some(Kind::RealArray))
            || native.operation != CoreOp::ArrayMatMul
            || native.family != KernelFamily::Dense
            || call.result() != output.as_ref()
            || call.schema().is_some()
            || p.node(def.body).callee_type.is_some()
            || !matches!(&p.node(def.body).evidence, Some(Operation::Builtin(name)) if name == "arr.mul")
        {
            return None;
        }
        for (index, (&operand, &formal)) in [a, b].into_iter().zip(&def.formals).enumerate() {
            if !matches!(p.node(operand).kind, ExprKind::Load(symbol) if symbol == formal)
                || Kind::of_type(&p.node(operand).ty) != Some(Kind::RealArray)
                || self
                    .slots
                    .binding(formal)
                    .is_none_or(|slot| slot.layout != layout || slot.index != index)
                || self.slots.read(operand) != Some(DirectSlot::Current(index))
            {
                return None;
            }
        }
        Some(origin)
    }

    fn site<const ARITY: usize>(
        &mut self,
        owner: Origin,
        id: ExprId,
        operation: CoreOp,
        lift: Option<LiftMode>,
    ) -> Option<[ExprId; ARITY]> {
        let call = self.ir.kernel_call(id)?;
        let node = self.ir.program().node(id);
        let operands: [ExprId; ARITY] = call.operands().try_into().ok()?;
        let spec = builtins::for_operation(operation)?;
        let evidence = match operation {
            // Keep the exact Numeric witness, but use the startup owner and
            // family below; this does not authorize staged Negate fusion.
            CoreOp::Negate => NativeKernelSite::admit_dense_negate(self.ir, id).is_some(),
            CoreOp::Add | CoreOp::Mul => matches!(&node.evidence,
                Some(Operation::Numeric { operator, result })
                    if operator == spec.canonical && result == &node.ty),
            _ => matches!(&node.evidence, Some(Operation::Builtin(name))
                if builtins::lookup(name).and_then(|entry| entry.op) == Some(operation)),
        };
        if operation != call.operation()
            || spec.arity != ARITY
            || spec.availability != Availability::Runtime
            || call.lift() != lift
            || call.schema().is_some()
            || node.callee_type.is_some()
            || call.result() != &node.ty
            || !evidence
        {
            return None;
        }
        let types = operands
            .each_ref()
            .map(|id| &self.ir.program().node(*id).ty);
        let contract = spec.execution_contract(&types, call.result(), lift);
        // Range is not in the general callback-free catalogue. This closed
        // integer form calls only range_with_fuel; its exact endpoint types
        // and every authored operand are separately verified by the recipe walk.
        let checked_transpose = operation == CoreOp::Transpose
            && NativeKernelSite::admit(self.ir, id)
                .is_some_and(|site| site.family == KernelFamily::Dense);
        if contract.effect != Effect::Pure
            || (operation != CoreOp::Range
                && !checked_transpose
                && contract.callbacks != CallbackBehavior::NoCallbacks)
        {
            return None;
        }
        self.sites.push(Site {
            owner,
            kernel: NativeKernelSite {
                origin: id,
                operation,
                family: KernelFamily::StartupNumericData,
            },
        });
        Some(operands)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        super::{lower, verify, Binding, Callee, ExecutableModule, Instruction},
        StartupClaim, VerifiedStartup,
    };
    use super::*;
    use crate::{parser, semantic};

    const SLOTS: &str = include_str!("../../../../../benchmarks/initium_ii/eager-range-slots.flx");
    const COMPARE: &str =
        include_str!("../../../../../benchmarks/initium_ii/eager-real-compare.flx");

    #[test]
    fn closed_data_rejects_forged_read_operation_lift_and_startup_lease() {
        let syntax = parser::parse(SLOTS).unwrap();
        let program = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = program.execution_ir();
        let mut image = lower::islands_closed_data(ir).unwrap();
        verify::module_with_closed_data(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());
        let lease = VerifiedStartup::claim(ir, &image).unwrap().unwrap();
        lease.verify_attachment(ir, &image).unwrap();

        let StartupClaim::ClosedData(proof) = &image.startup_claim else {
            panic!("missing numeric data startup certificate");
        };
        let proof = proof.clone();
        assert_eq!(proof.0.sites.len(), 3);
        let mut read = proof
            .0
            .reads
            .iter()
            .filter(|edge| edge.publication.kind == Kind::Integer);
        let lo = *read.next().unwrap();
        let hi = *read.next().unwrap();
        assert_ne!(lo.symbol, hi.symbol);
        let pc = image
            .code
            .iter()
            .position(|instruction| {
                instruction.source == hi.expression
                    && matches!(instruction.op, Instruction::Read { .. })
            })
            .unwrap();
        let original = image.code[pc].op.clone();
        let Instruction::Read { dest, .. } = original else {
            unreachable!()
        };
        image.code[pc].op = Instruction::Read {
            dest,
            binding: Binding::Lexical(lo.symbol),
        };
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.code[pc].op = original;

        let sites = &mut image.sites;
        let cast = sites
            .iter()
            .position(|site| matches!(site.callee, Callee::Native(site) if site.operation == CoreOp::ToReal))
            .unwrap();
        sites[cast].lift = Some(LiftMode::LeftSequence);
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.sites[cast].lift = Some(LiftMode::LeftArray);

        let correct = image.sites[cast].callee;
        let Callee::Native(mut forged) = correct else {
            unreachable!()
        };
        forged.family = KernelFamily::Dense;
        image.sites[cast].callee = Callee::Native(forged);
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.sites[cast].callee = correct;

        let mut sites = proof.0.sites.clone();
        sites[0].kernel.origin = hi.expression;
        image.startup_claim = StartupClaim::ClosedData(DataStartup(Rc::new(Recipe {
            sites,
            reads: proof.0.reads.clone(),
            matrix_calls: proof.0.matrix_calls.clone(),
        })));
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        assert!(lease.verify_attachment(ir, &image).is_err());
        image.startup_claim = StartupClaim::ClosedData(proof);
        verify::module_with_closed_data(ir, &image).unwrap();

        let foreign_source = SLOTS.replace("hi := 4z", "hi := 5z");
        let foreign_syntax = parser::parse(&foreign_source).unwrap();
        let foreign = semantic::prepare(&foreign_syntax, semantic::Mode::Script).unwrap();
        assert!(lease
            .verify_attachment(foreign.execution_ir(), &image)
            .is_err());
    }

    #[test]
    fn closed_data_declines_other_sources_or_an_unowned_later_initializer() {
        for source in [
            SLOTS.replace(".. lo hi", "[1z 2z 3z 4z]"),
            SLOTS.replace("lo := 1z", "lo := + 0z 1z"),
            SLOTS.replace("a := :r integral", "a := :r integral\nb := - a 1r"),
        ] {
            let syntax = parser::parse(&source).unwrap();
            let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            assert!(
                ExecutableModule::admit_closed_data_islands(prepared.execution_ir())
                    .unwrap()
                    .is_none(),
                "{source}"
            );
        }
    }

    #[test]
    fn closed_data_real_compare_rederives_owner_lift_operands_and_evidence() {
        let syntax = parser::parse(COMPARE).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::islands_closed_data(ir).unwrap();
        let StartupClaim::ClosedData(proof) = &image.startup_claim else {
            panic!("missing comparison recipe");
        };
        let proof = proof.clone();
        let compare = proof
            .0
            .sites
            .iter()
            .position(|site| site.kernel.operation == CoreOp::Le)
            .unwrap();
        let negates: Vec<_> = proof
            .0
            .sites
            .iter()
            .filter(|site| site.kernel.operation == CoreOp::Negate)
            .collect();
        let [standalone, nested] = negates.as_slice() else {
            panic!("expected two independent negations");
        };
        assert_ne!(standalone.owner, nested.owner);
        assert_eq!(nested.owner, proof.0.sites[compare].owner);
        assert_eq!(proof.0.sites.len(), 6);

        let mut forged = proof.0.sites.clone();
        forged[compare].owner = standalone.owner;
        image.startup_claim = StartupClaim::ClosedData(DataStartup(Rc::new(Recipe {
            sites: forged,
            reads: proof.0.reads.clone(),
            matrix_calls: proof.0.matrix_calls.clone(),
        })));
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.startup_claim = StartupClaim::ClosedData(proof);

        let at = image
            .sites
            .iter()
            .position(|site| matches!(site.callee, Callee::Native(kernel) if kernel.operation == CoreOp::Le))
            .unwrap();
        let original = image.sites[at].clone();
        assert_eq!(original.lift, Some(LiftMode::ArrayPair));
        image.sites[at].lift = Some(LiftMode::LeftArray);
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.sites[at] = original.clone();
        image.sites[at].operands.first.0 += 1;
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.sites[at] = original.clone();
        image.sites[at].evidence = Some(Operation::Builtin(">".into()));
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.sites[at] = original;
        verify::module_with_closed_data(ir, &image).unwrap();
        assert!(VerifiedStartup::claim(ir, &image).unwrap().is_some());
    }

    #[test]
    fn closed_data_real_compare_declines_other_relations_and_scalar_broadcast() {
        for operation in ["< (-: a) a", "<= (-: a) 0r", "<= -1r a"] {
            let source = COMPARE.replace("<= (-: a) a", operation);
            let syntax = parser::parse(&source).unwrap();
            let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            assert!(
                ExecutableModule::admit_closed_data_islands(prepared.execution_ir())
                    .unwrap()
                    .is_none(),
                "{source}"
            );
        }
    }

    #[test]
    fn closed_data_literal_broadcast_verifies_numeric_witness_and_excludes_computed_scalars() {
        const SOURCE: &str =
            include_str!("../../../../../benchmarks/initium_ii/eager-real-arithmetic.flx");
        let syntax = parser::parse(SOURCE).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::islands_closed_data(ir).unwrap();
        for operation in [CoreOp::Add, CoreOp::Mul] {
            let at = image
                .sites
                .iter()
                .position(|site| matches!(site.callee, Callee::Native(kernel) if kernel.operation == operation))
                .unwrap();
            let original = image.sites[at].clone();
            assert_eq!(original.lift, Some(LiftMode::LeftArray));
            image.sites[at].lift = Some(LiftMode::RightArray);
            assert!(verify::module_with_closed_data(ir, &image).is_err());
            image.sites[at] = original.clone();
            image.sites[at].evidence = Some(Operation::Builtin("literal".into()));
            assert!(verify::module_with_closed_data(ir, &image).is_err());
            image.sites[at] = original;
        }
        verify::module_with_closed_data(ir, &image).unwrap();
        assert!(VerifiedStartup::claim(ir, &image).unwrap().is_some());

        for argument in ["+ (* a (+ 1r 2r)) 2r", "+ (* 3r a) 2r", "+ (* a 3r) a"] {
            let changed = SOURCE.replace("+ (* a 3r) 2r", argument);
            let syntax = parser::parse(&changed).unwrap();
            let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            assert!(
                ExecutableModule::admit_closed_data_islands(prepared.execution_ir())
                    .unwrap()
                    .is_none(),
                "{changed}"
            );
        }
    }

    #[test]
    fn closed_data_matrix_wrapper_binds_exact_owner_operands_and_transpose() {
        const SOURCE: &str =
            include_str!("../../../../../benchmarks/initium_ii/eager-real-matrix-wrapper.flx");
        let source = SOURCE.replace(
            "a := :r",
            "other(x:array[r], y:array[r]):array[r] := arr.mul x y\na := :r",
        );
        let syntax = parser::parse(&source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::islands_closed_data(ir).unwrap();
        let StartupClaim::ClosedData(proof) = &image.startup_claim else {
            panic!("missing matrix startup certificate");
        };
        let proof = proof.clone();
        let &[call] = proof.0.matrix_calls.as_ref() else {
            panic!("expected one startup wrapper call");
        };
        let (at, target) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(at, site)| {
                if let Callee::Direct(function) = site.callee {
                    Some((at, function))
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(image.functions[target.0 as usize].origin, call.wrapper);
        let (other, same_signature) = image
            .functions
            .iter()
            .enumerate()
            .find(|(_, f)| matches!(f.origin, Origin::Named { .. }) && f.origin != call.wrapper)
            .unwrap();
        assert_eq!(
            same_signature.result,
            image.functions[target.0 as usize].result
        );
        let named = same_signature.origin;
        let original = image.sites[at].clone();
        image.sites[at].callee = Callee::Direct(super::super::FunctionId(other as u32));
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.sites[at] = original.clone();
        image.sites[at].operands.first.0 += 1;
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.sites[at] = original;

        let mut forged = proof.0.matrix_calls.clone();
        forged[0].wrapper = named;
        image.startup_claim = StartupClaim::ClosedData(DataStartup(Rc::new(Recipe {
            sites: proof.0.sites.clone(),
            reads: proof.0.reads.clone(),
            matrix_calls: forged,
        })));
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.startup_claim = StartupClaim::ClosedData(proof);

        let site = image
            .sites
            .iter_mut()
            .find_map(|site| match site.callee {
                Callee::Native(kernel) if kernel.operation == CoreOp::Transpose => Some(site),
                _ => None,
            })
            .unwrap();
        let Callee::Native(transpose) = site.callee else {
            unreachable!();
        };
        site.callee = Callee::Native(NativeKernelSite {
            family: KernelFamily::Dense,
            ..transpose
        });
        assert!(verify::module_with_closed_data(ir, &image).is_err());
        image.sites.iter_mut().find(|site|
            matches!(site.callee, Callee::Native(kernel) if kernel.operation == CoreOp::Transpose)
        ).unwrap().callee = Callee::Native(transpose);
        verify::module_with_closed_data(ir, &image).unwrap();
        assert!(VerifiedStartup::claim(ir, &image).unwrap().is_some());
    }

    #[test]
    fn ordinary_matrix_calls_preserve_failures_without_a_special_wrapper_shape() {
        const SOURCE: &str =
            include_str!("../../../../../benchmarks/initium_ii/eager-real-matrix-wrapper.flx");
        for changed in [
            SOURCE.replace("arr.mul a b", "arr.mul b a"),
            SOURCE.replace("arr.mul a b", "arr.mul a a"),
            SOURCE.replace("multiply a (|: a)", "multiply a a"),
            SOURCE.replace(
                "gram := multiply a (|: a)",
                "b := a\ngram := multiply a (|: b)",
            ),
            SOURCE.replace(
                "gram := multiply a (|: a)",
                "b := |: a\ngram := arr.mul a b",
            ),
        ] {
            let syntax = parser::parse(&changed).unwrap();
            let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            if let Some(image) = ExecutableModule::admit_closed_data_islands(ir).unwrap() {
                // Ordinary verified invocation can now own these calls too;
                // it must retain the actual before-root dimension failures.
                verify::module_with_closed_data(ir, &image).unwrap();
                for optimize in [false, true] {
                    let run = |backend: crate::ExecutionBackend| {
                        backend.during(|| {
                            crate::run_source_with_options(
                                &changed,
                                crate::RuntimeOptions {
                                    optimize,
                                    ..crate::RuntimeOptions::default()
                                },
                            )
                            .map(|output| (output.status, output.stdout))
                        })
                    };
                    assert_eq!(
                        run(crate::ExecutionBackend::Vm),
                        run(crate::ExecutionBackend::Hir),
                        "{changed}"
                    );
                }
            }
        }
    }
}
