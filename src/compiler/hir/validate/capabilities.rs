//! Re-derive nominal class capabilities from the admitted HIR's own
//! declarations, not runtime tags or a previously trusted inference result.
use super::{invalid, operations::relational_same, CoreOp, Error, HirProgram, Span};
use crate::hir::{program::NominalLayout, Definition, ExprKind, ExprNode, Step, Target};
use crate::resolve::SymbolId;
use crate::types::{
    nominal_context_requirements, Capabilities, CapabilityMember, Class, Constraint,
    ConstructorHead, ConstructorHeadRef, NominalId, Prim, Row, Scheme, Type,
};
const QUERY_TYPE_ID: usize = usize::MAX - 128;
const STREAM_TYPE_ID: usize = usize::MAX - 130;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
};

pub(in crate::compiler::hir) fn closed_table_equality(
    program: &HirProgram,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    let [left @ Type::Table(_), right @ Type::Table(_)] = inputs else {
        return false;
    };
    if *output != Type::Prim(Prim::B) || !relational_same(left, right) {
        return false;
    }
    closed_capability(program, Class::Eq, left)
}

pub(in crate::compiler::hir) fn closed_capability(
    program: &HirProgram,
    class: Class,
    ty: &Type,
) -> bool {
    let capabilities = CheckedCapabilities::new(program);
    capabilities.require(class, ty, Span::default()).is_ok()
        && capabilities.pending.into_inner().is_empty()
}

pub(super) struct CheckedCapabilities<'a> {
    pub(super) program: &'a HirProgram,
    scalar: Capabilities,
    nominal: OnceCell<Capabilities>,
    current: Cell<usize>,
    pending: RefCell<Vec<(usize, Constraint)>>,
    declarations: OnceCell<HashMap<SymbolId, &'a Definition>>,
    constructor_uses: RefCell<Vec<(usize, u32)>>,
    nominal_arities: OnceCell<HashMap<&'a NominalId, Option<usize>>>,
    body_declarations: OnceCell<HashMap<usize, &'a Definition>>,
}

impl<'a> CheckedCapabilities<'a> {
    pub(super) fn new(program: &'a HirProgram) -> Self {
        Self {
            program,
            scalar: Capabilities::default(),
            nominal: OnceCell::new(),
            current: Cell::new(0),
            pending: RefCell::default(),
            declarations: OnceCell::new(),
            constructor_uses: RefCell::new(Vec::new()),
            nominal_arities: OnceCell::new(),
            body_declarations: OnceCell::new(),
        }
    }

    fn derive(&self) -> Capabilities {
        let mut group: BTreeMap<NominalId, Vec<CapabilityMember>> = BTreeMap::new();
        for (owner, layout) in &self.program.nominal_schemas {
            let (params, fields) = match layout {
                NominalLayout::Closed(schema) => match &**schema {
                    crate::hir::TableSchema::Named(fields) => (Vec::new(), fields.clone()),
                    _ => continue,
                },
                NominalLayout::Parametric { params, template } => {
                    (params.clone(), template.fields.clone())
                }
            };
            group.insert(
                owner.clone(),
                vec![CapabilityMember {
                    params,
                    parts: fields,
                }],
            );
        }
        for (id, ctor) in &self.program.constructors {
            let params = self
                .program
                .constructor_parameters
                .get(id)
                .cloned()
                .unwrap_or_default();
            group
                .entry(ctor.owner.clone())
                .or_default()
                .push(CapabilityMember {
                    params,
                    parts: ctor
                        .payload
                        .iter()
                        .map(|ty| (ctor.name.to_string(), ty.clone()))
                        .collect(),
                });
        }
        let mut catalogue = Capabilities::default();
        catalogue.extend(group);
        catalogue.register_ordered_effects(self.program.ordered_effects.keys().cloned());
        catalogue.register_context_methods(self.program.contextual_methods.keys().cloned());
        catalogue.register_nominal_payloads(self.program.nominal_payload_positions.clone());
        for ((owner, role), id) in &self.program.contextual_methods {
            if let (Some(&position), Some(def)) = (
                self.program.nominal_payload_positions.get(owner),
                self.definitions().get(id),
            ) {
                if let Some(slots) = nominal_context_requirements(
                    position,
                    self.program.nominal_constructor_positions.get(owner),
                    *role,
                    &def.scheme,
                ) {
                    catalogue.register_context_requirements(owner.clone(), *role, slots);
                }
            }
        }
        catalogue
    }

    pub(super) fn require(&self, class: Class, ty: &Type, at: Span) -> Result<(), Error> {
        let catalogue = if ty
            .find_map(|t| {
                (matches!(t, Type::Nominal(_) | Type::Applied(_, _)) && t.array_element().is_none())
                    .then_some(())
            })
            .is_some()
        {
            self.nominal.get_or_init(|| self.derive())
        } else {
            &self.scalar
        };
        let mut leaves = Vec::new();
        catalogue
            .obligations(class, ty, &mut leaves)
            .map_err(|why| invalid(at, why))?;
        self.record_requirements(leaves);
        Ok(())
    }

    pub(super) fn require_nominal_role(
        &self,
        role: crate::core::operation::ContextMethod,
        ty: &Type,
        at: Span,
    ) -> Result<(), Error> {
        let (owner, args) = ty
            .nominal_parts()
            .ok_or_else(|| invalid(at, "expected nominal contextual owner"))?;
        let mut leaves = Vec::new();
        self.nominal
            .get_or_init(|| self.derive())
            .nominal_role_obligations(owner, role, args, &mut leaves)
            .map_err(|why| invalid(at, why))?;
        self.record_requirements(leaves);
        Ok(())
    }

    fn record_requirements(&self, leaves: Vec<Constraint>) {
        if !leaves.is_empty() {
            self.pending.borrow_mut().extend(
                leaves
                    .into_iter()
                    .map(|constraint| (self.current.get(), constraint)),
            );
        }
    }

    pub(super) fn structure(
        &self,
        op: CoreOp,
        inputs: &[&Type],
        output: &Type,
        at: Span,
    ) -> Result<(), Error> {
        use crate::core::operation::ContextForm;

        if *output == Type::Never && inputs.contains(&&Type::Never) {
            return Ok(());
        }
        let Some(Type::ApplyCtor(head, _)) = inputs.last().copied() else {
            return Ok(());
        };
        let required = if op == CoreOp::Fold {
            Class::Foldable
        } else if ContextForm::evidence_form(op)
            .or_else(|| op.context_signature().map(|signature| signature.form))
            .is_some_and(ContextForm::collects)
        {
            Class::Traversable
        } else {
            return Ok(());
        };
        self.require(required, &Class::constructor_obligation(*head), at)
    }

    pub(super) fn definitions(&self) -> &HashMap<SymbolId, &'a Definition> {
        self.declarations.get_or_init(|| {
            let mut defs: HashMap<_, _> = self
                .program
                .groups
                .iter()
                .flatten()
                .map(|d| (d.symbol, d))
                .collect();
            for node in &self.program.arena {
                if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &node.kind
                {
                    for step in steps {
                        if let Step::Define(d) = step {
                            defs.insert(d.symbol, d);
                        }
                    }
                }
            }
            defs
        })
    }

    pub(super) fn nominal_arity(&self, id: &NominalId) -> Option<usize> {
        if matches!(
            (id.id, id.name.as_str()),
            (usize::MAX, "array") | (QUERY_TYPE_ID, "query") | (STREAM_TYPE_ID, "stream")
        ) {
            return Some(1);
        }
        self.nominal_arities
            .get_or_init(|| {
                let mut heads = HashMap::new();
                let mut include = |owner: &'a NominalId, arity| {
                    heads
                        .entry(owner)
                        .and_modify(|prior| {
                            // Public constructor owners can be edited after lowering.
                            // Conflicting arities invalidate the owner regardless of order.
                            if *prior != Some(arity) {
                                *prior = None;
                            }
                        })
                        .or_insert(Some(arity));
                };
                for (owner, layout) in &self.program.nominal_schemas {
                    include(
                        owner,
                        match layout {
                            NominalLayout::Parametric { params, .. } => params.len(),
                            NominalLayout::Closed(_) => 0,
                        },
                    );
                }
                for (id, constructor) in &self.program.constructors {
                    let arity = self
                        .program
                        .constructor_parameters
                        .get(id)
                        .map_or(0, Vec::len);
                    include(&constructor.owner, arity);
                }
                heads
            })
            .get(id)
            .copied()
            .flatten()
    }

    pub(super) fn declared_scheme(&self, id: SymbolId) -> Option<&Scheme> {
        self.definitions().get(&id).map(|def| &def.scheme)
    }

    pub(super) fn visit(
        &self,
        i: usize,
        node: &ExprNode,
        strict_scalar: bool,
    ) -> Result<(), Error> {
        self.current.set(i);
        let (id, actual) = match &node.kind {
            ExprKind::Reference(Target::Symbol(id)) | ExprKind::Load(id) => (id, Some(&node.ty)),
            ExprKind::Call(Target::Symbol(id), _) => (id, node.callee_type.as_ref()),
            _ => return Ok(()),
        };
        let Some(def) = self.definitions().get(id) else {
            return Ok(());
        };
        let scalar_lift = matches!(
            &node.evidence,
            Some(crate::core::operation::Operation::ScalarLift)
        );
        let mut classes = def
            .scheme
            .constraints
            .iter()
            .filter(|c| {
                matches!(c.class, Class::Eq | Class::Hash | Class::Exact)
                    || c.class.contextual().is_some()
                    || (scalar_lift && c.class == Class::Num)
                    || (strict_scalar && matches!(c.class, Class::Num | Class::Ord))
            })
            .peekable();
        let has_constructor = def.scheme.ty.contains_abstract_constructor();
        if classes.peek().is_none() && !has_constructor && !scalar_lift {
            return Ok(());
        }
        let bad = || {
            invalid(
                node.span,
                "invalid HIR instance of a capability-constrained or constructor-polymorphic definition",
            )
        };
        let actual = actual.ok_or_else(bad)?;
        if has_constructor {
            actual.visit(|t| {
                if let Some(id) = t.constructor_variable_id() {
                    self.constructor_uses.borrow_mut().push((i, id));
                }
            });
            let body_owner = self
                .body_declarations
                .get_or_init(|| {
                    self.definitions()
                        .values()
                        .map(|&d| (d.body.0, d))
                        .collect()
                })
                .get(&i);
            if let Some(owner) = body_owner {
                let mut expected = &owner.scheme.ty;
                for _ in &owner.formals {
                    let Type::Fun(_, out) = expected else {
                        return Err(bad());
                    };
                    expected = out;
                }
                if node.ty != Type::Never && !relational_same(&node.ty, expected) {
                    return Err(bad());
                }
            }
            if let ExprKind::Call(_, operands) = &node.kind {
                let mut output = actual;
                let mut bottom = false;
                for operand in operands {
                    let Type::Fun(input, rest) = output else {
                        return Err(bad());
                    };
                    let operand = self.program.arena.get(operand.0).ok_or_else(bad)?;
                    if operand.ty == Type::Never {
                        bottom = true;
                    } else if !relational_same(&operand.ty, input) {
                        return Err(bad());
                    }
                    output = rest;
                }
                if (bottom && node.ty != Type::Never)
                    || (!bottom && !relational_same(&node.ty, output))
                {
                    return Err(bad());
                }
            }
        }
        let mut types = HashMap::new();
        let mut rows = HashMap::new();
        let mut constructors = HashMap::new();
        if !match_instance(
            &def.scheme.ty,
            actual,
            &mut types,
            &mut rows,
            &mut constructors,
            &|owner| self.program.nominal_payload_positions.get(owner).copied(),
        ) {
            return Err(bad());
        }
        if constructors.values().any(
            |head| matches!(head, ConstructorHeadRef::Named(id) if self.nominal_arity(id) != Some(1)
                || self.program.nominal_constructor_positions.get(id).is_some_and(|slots| slots.contains(&0))),
        ) {
            return Err(invalid(
                node.span,
                "unknown unary nominal constructor in HIR instance",
            ));
        }
        if constructors.values().any(|head| {
            matches!(head,
            ConstructorHeadRef::NamedFixed(owner, before, after)
                if self.nominal_arity(owner) != Some(before.len() + 1 + after.len()))
        }) {
            return Err(invalid(
                node.span,
                "invalid fixed nominal constructor in HIR instance",
            ));
        }
        for c in classes {
            match &c.ty {
                Type::ApplyCtor(head, payload)
                    if c.class.contextual().is_some() && **payload == Type::Prim(Prim::Unit) =>
                {
                    let witness = constructors
                        .get(head)
                        .copied()
                        .ok_or_else(bad)?
                        .owned()
                        .apply(Type::Prim(Prim::Unit));
                    self.require(c.class, &witness, node.span)?;
                }
                Type::Var(v) => {
                    self.require(c.class, types.get(v).copied().ok_or_else(bad)?, node.span)?
                }
                Type::Record(Row {
                    fields,
                    tail: Some(v),
                }) if fields.is_empty() => self.require(
                    c.class,
                    &Type::Record(rows.get(v).cloned().ok_or_else(bad)?),
                    node.span,
                )?,
                _ => return Err(bad()),
            }
        }
        Ok(())
    }

    /// The postorder ownership pass has proved each body spans [begin,end].
    /// A variable quantified by the nearest owning declaration may only rely
    /// on that declaration's constraints, including a captured outer variable.
    /// Variables internal to an expression (e.g. the payload of ?0) need not
    /// appear in a published signature and cannot be specialized by a caller.
    pub(super) fn check_scopes(&self, begins: &[usize]) -> Result<(), Error> {
        let pending = self.pending.borrow();
        let constructor_uses = self.constructor_uses.borrow();
        if pending.is_empty() && constructor_uses.is_empty() {
            return Ok(());
        }
        let mut owners: HashMap<u32, Vec<&Definition>> = HashMap::new();
        for &d in self.definitions().values() {
            for &v in &d.scheme.vars {
                owners.entry(v).or_default().push(d);
            }
        }
        let mut constructor_owners: HashMap<u32, Vec<&Definition>> = HashMap::new();
        if !constructor_uses.is_empty() {
            for &d in self.definitions().values() {
                let mut found = HashSet::new();
                d.scheme.ty.visit(|ty| {
                    if let Some(id) = ty.constructor_variable_id() {
                        if d.scheme.vars.contains(&id) && found.insert(id) {
                            constructor_owners.entry(id).or_default().push(d);
                        }
                    }
                });
            }
        }
        for (site, id) in constructor_uses.iter() {
            if !constructor_owners.get(id).is_some_and(|owners| {
                owners
                    .iter()
                    .any(|d| (begins[d.body.0]..=d.body.0).contains(site))
            }) {
                return Err(invalid(
                    self.program.arena[*site].span,
                    "unowned abstract constructor in HIR instance",
                ));
            }
        }
        for (site, c) in pending.iter() {
            let var = match &c.ty {
                Type::Var(v) => *v,
                Type::Record(Row { tail: Some(v), .. }) => *v,
                Type::ApplyCtor(v, _) if c.class.contextual().is_some() => *v,
                _ => {
                    return Err(invalid(
                        self.program.arena[*site].span,
                        "invalid abstract class obligation",
                    ))
                }
            };
            if let Some(owner) = owners
                .get(&var)
                .into_iter()
                .flatten()
                .copied()
                .filter(|d| (begins[d.body.0]..=d.body.0).contains(site))
                .min_by_key(|d| d.body.0 - begins[d.body.0])
            {
                if c.class.contextual().is_some()
                    && owner
                        .scheme
                        .ty
                        .find_map(|ty| (ty.constructor_variable_id() == Some(var)).then_some(()))
                        .is_none()
                {
                    return Err(invalid(
                        self.program.arena[*site].span,
                        "HIR constructor witness cannot be supplied by the declaration signature",
                    ));
                }
                if !owner
                    .scheme
                    .constraints
                    .iter()
                    .any(|q| q.ty == c.ty && q.class.entails(c.class))
                {
                    return Err(invalid(
                        self.program.arena[*site].span,
                        format!(
                            "HIR declaration lacks {} {} for its checked operation",
                            c.class, c.ty
                        ),
                    ));
                }
            } else if c.class.contextual().is_some() {
                return Err(invalid(
                    self.program.arena[*site].span,
                    "HIR contextual operation has no lexical constructor witness",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn reference(
        &self,
        op: CoreOp,
        arity: usize,
        mut output: &Type,
        at: Span,
    ) -> Result<(), Error> {
        let mut inputs = Vec::with_capacity(arity);
        for _ in 0..arity {
            let Type::Fun(input, rest) = output else {
                return Err(invalid(
                    at,
                    "incomplete HIR capability-bearing callable type",
                ));
            };
            inputs.push(input.as_ref());
            output = rest;
        }
        self.operation(op, &inputs, output, at)
    }

    pub(super) fn operation(
        &self,
        op: CoreOp,
        inputs: &[&Type],
        output: &Type,
        at: Span,
    ) -> Result<(), Error> {
        use CoreOp::*;
        if *output == Type::Never && inputs.contains(&&Type::Never) {
            return Ok(());
        }
        let bad = || {
            invalid(
                at,
                "HIR operands disagree with checked equality or key contract",
            )
        };
        let key = |i: usize| match inputs.get(i) {
            Some(Type::Fun(_, out)) => Ok(out.as_ref()),
            _ => Err(bad()),
        };
        let hash = |i| self.require(Class::Hash, key(i)?, at);
        match op {
            Div => {
                use crate::builtins::MathShape;
                use crate::hir::LiftMode;

                let failure = || invalid(at, "invalid HIR division signature");
                let [left, right] = inputs else {
                    return Err(failure());
                };
                // Preserve the existing complex-specific diagnostic. Its
                // independent validator checks both operand and result shape.
                if [*left, *right, output]
                    .into_iter()
                    .any(|ty| MathShape::of(ty).inner(ty) == Some(&Type::Prim(Prim::Cx)))
                {
                    return Ok(());
                }
                let shape = match LiftMode::for_operands(left, Some(right))
                    .map_err(|why| invalid(at, why))?
                {
                    LiftMode::Scalar => MathShape::Scalar,
                    LiftMode::LeftSequence | LiftMode::RightSequence | LiftMode::Pairwise => {
                        MathShape::Sequence
                    }
                    _ => MathShape::Dense,
                };
                let leaf = shape.inner(output).ok_or_else(failure)?;
                for &input in inputs {
                    let input = MathShape::of(input).inner(input).ok_or_else(failure)?;
                    match leaf {
                        Type::Prim(Prim::Q) => self.require(Class::Exact, input, at)?,
                        Type::Prim(Prim::R) if leaf == input => {}
                        _ => return Err(failure()),
                    }
                }
            }
            Equal | NotEqual | EqualWhole => {
                let [left, right] = inputs else {
                    return Err(bad());
                };
                // A whole dense comparison allows promotion between exact element
                // domains; otherwise its operands are entire structural values.
                use crate::builtins::MathShape;
                let (a, b, shape) = if op == EqualWhole {
                    let (a, b) = match (left.array_element(), right.array_element()) {
                        (Some(a), Some(b)) => (a, b),
                        _ => (*left, *right),
                    };
                    (a, b, MathShape::Scalar)
                } else {
                    let l = MathShape::of(left);
                    let r = MathShape::of(right);
                    let shape = match (l, r) {
                        (MathShape::Scalar, b) => b,
                        (a, MathShape::Scalar) => a,
                        (a, b) if a == b => a,
                        _ => return Err(bad()),
                    };
                    (
                        l.inner(left).ok_or_else(bad)?,
                        r.inner(right).ok_or_else(bad)?,
                        shape,
                    )
                };
                self.require(Class::Eq, a, at)?;
                self.require(Class::Eq, b, at)?;
                let exact =
                    |t: &Type| matches!(t, Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D));
                if !(relational_same(a, b) || exact(a) && exact(b)) {
                    return Err(bad());
                }
                if *output != shape.wrap(Type::Prim(Prim::B)) {
                    return Err(bad());
                }
            }
            DistinctBy => {
                let [Type::Fun(argument, _), source] = inputs else {
                    return Err(bad());
                };
                let row = match source {
                    Type::Seq(row) | Type::Table(row) => row,
                    _ => return Err(bad()),
                };
                if !relational_same(argument, row) || !relational_same(source, output) {
                    return Err(bad());
                }
                hash(0)?;
            }
            Group => {
                let ty = key(0)?;
                let Type::Dict(k, v) = output else {
                    return Err(bad());
                };
                if !relational_same(ty, k) || !relational_same(inputs[1], v) {
                    return Err(bad());
                }
                hash(0)?;
            }
            InnerJoin | LeftJoin | SemiJoin | AntiJoin | RightJoin | FullJoin | QueryJoin
            | QueryLeft | QuerySemi | QueryAnti => {
                if !relational_same(key(0)?, key(1)?) {
                    return Err(bad());
                }
                hash(0)?;
            }
            GroupedReduce => {
                let ok = match (inputs, output) {
                    (
                        [Type::Fun(row, key), Type::Fun(groups, summary), source @ Type::Table(input)],
                        Type::Table(out),
                    ) => match out.as_ref() {
                        Type::Record(result) if result.tail.is_none() => {
                            match result.fields.as_slice() {
                                [(k, k_ty), (s, s_ty)] => {
                                    k == "key"
                                        && s == "summary"
                                        && relational_same(row, input)
                                        && relational_same(groups, source)
                                        && relational_same(key, k_ty)
                                        && relational_same(summary, s_ty)
                                }
                                _ => false,
                            }
                        }
                        _ => false,
                    },
                    _ => false,
                };
                if !ok {
                    return Err(bad());
                }
                hash(0)?;
            }
            QuerySort | QuerySortAsc | QuerySortDesc => self.require(Class::Ord, key(0)?, at)?,
            QueryAggregate | Aggregate | TablePivot | WindowRownum | WindowRank
            | WindowDenseRank | WindowCumsum => hash(0)?,
            WindowLag | WindowLead | WindowRollMean => hash(1)?,
            op if op.grouped_summary() => {
                hash(usize::from(op == GroupQuantile))?;
                if op == GroupDistinctCount {
                    hash(1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub(in crate::compiler::hir) fn same_head(
    a: ConstructorHeadRef<'_>,
    b: ConstructorHeadRef<'_>,
) -> bool {
    use ConstructorHeadRef::*;
    match (a, b) {
        (Result(a), Result(b)) | (ActRes(a), ActRes(b)) => relational_same(a, b),
        (NamedFixed(a, before_a, after_a), NamedFixed(b, before_b, after_b)) => {
            a == b
                && before_a.len() == before_b.len()
                && after_a.len() == after_b.len()
                && before_a
                    .iter()
                    .chain(after_a)
                    .zip(before_b.iter().chain(after_b))
                    .all(|(x, y)| relational_same(x, y))
        }
        _ => a == b,
    }
}

fn establish_head<'a>(
    id: u32,
    head: ConstructorHeadRef<'a>,
    constructors: &mut HashMap<u32, ConstructorHeadRef<'a>>,
) -> bool {
    same_head(*constructors.entry(id).or_insert(head), head)
}

/// Match a checked instance directionally; no metavariables are allocated and
/// actual types never become more concrete merely to make a HIR call valid.
fn match_instance<'a>(
    template: &Type,
    actual: &'a Type,
    types: &mut HashMap<u32, &'a Type>,
    rows: &mut HashMap<u32, Row>,
    constructors: &mut HashMap<u32, ConstructorHeadRef<'a>>,
    payload_at: &impl Fn(&NominalId) -> Option<usize>,
) -> bool {
    use Type::*;
    match (template, actual) {
        (Var(_), Constructor(_)) => false,
        (Var(v), t) => relational_same(types.entry(*v).or_insert(t), t),
        (ApplyCtor(v, item), t) => {
            let Some((head, instance)) = t.constructor_parts(payload_at) else {
                return false;
            };
            establish_head(*v, head, constructors)
                && match_instance(item, instance, types, rows, constructors, payload_at)
        }
        (Constructor(a), Constructor(b)) => match (a.as_ref(), b.as_ref()) {
            (ConstructorHead::Var(id), actual) => {
                establish_head(*id, actual.borrowed(), constructors)
            }
            (ConstructorHead::Result(a), ConstructorHead::Result(b))
            | (ConstructorHead::ActRes(a), ConstructorHead::ActRes(b)) => {
                match_instance(a, b, types, rows, constructors, payload_at)
            }
            (ConstructorHead::NamedFixed(a), ConstructorHead::NamedFixed(b)) => {
                a.owner == b.owner
                    && a.position == b.position
                    && a.fixed.len() == b.fixed.len()
                    && a.fixed
                        .iter()
                        .zip(&b.fixed)
                        .all(|(x, y)| match_instance(x, y, types, rows, constructors, payload_at))
            }
            _ => a == b,
        },
        (Seq(a), Seq(b))
        | (Table(a), Table(b))
        | (Optional(a), Optional(b))
        | (Action(a), Action(b)) => match_instance(a, b, types, rows, constructors, payload_at),
        (Fun(a, b), Fun(x, y)) | (Dict(a, b), Dict(x, y)) | (Result(a, b), Result(x, y)) => {
            match_instance(a, x, types, rows, constructors, payload_at)
                && match_instance(b, y, types, rows, constructors, payload_at)
        }
        (Tuple(a), Tuple(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| match_instance(a, b, types, rows, constructors, payload_at))
        }
        (Applied(id, a), Applied(other, b)) => {
            id == other
                && a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| match_instance(a, b, types, rows, constructors, payload_at))
        }
        (Record(a), Record(b)) => {
            if !a.fields.iter().all(|(label, ty)| {
                b.fields
                    .iter()
                    .find(|(l, _)| l == label)
                    .is_some_and(|(_, t)| {
                        match_instance(ty, t, types, rows, constructors, payload_at)
                    })
            }) {
                return false;
            }
            let Some(id) = a.tail else {
                return b.tail.is_none() && a.fields.len() == b.fields.len();
            };
            let rest = crate::types::Row {
                fields: b
                    .fields
                    .iter()
                    .filter(|(l, _)| !a.fields.iter().any(|(k, _)| k == l))
                    .cloned()
                    .collect(),
                tail: b.tail,
            };
            if let Some(previous) = rows.get(&id) {
                previous.tail == rest.tail
                    && previous.fields.len() == rest.fields.len()
                    && previous.fields.iter().all(|(l, t)| {
                        rest.fields
                            .iter()
                            .any(|(k, s)| k == l && relational_same(t, s))
                    })
            } else {
                rows.insert(id, rest);
                true
            }
        }
        _ => template == actual,
    }
}
pub(super) fn has_class_contract(op: CoreOp) -> bool {
    use CoreOp::*;
    op.grouped_summary()
        || matches!(
            op,
            Div | Equal
                | NotEqual
                | EqualWhole
                | Group
                | Aggregate
                | GroupedReduce
                | DistinctBy
                | InnerJoin
                | LeftJoin
                | SemiJoin
                | AntiJoin
                | RightJoin
                | FullJoin
                | QueryJoin
                | QueryLeft
                | QuerySemi
                | QueryAnti
                | QueryAggregate
                | QuerySort
                | QuerySortAsc
                | QuerySortDesc
                | TablePivot
                | WindowRownum
                | WindowRank
                | WindowDenseRank
                | WindowCumsum
                | WindowLag
                | WindowLead
                | WindowRollMean
        )
}
