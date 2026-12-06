//! Instantiate checked type and row evidence for a lexical callable application.
use super::Eval;
use crate::{
    core::operation::{ContextForm, ContextKind, ContextMethod},
    hir::{CallableDescriptor, CoreOp, EvidenceId, EvidencePlan, LiftMode},
    hir_eval::{resources, NumericResult, V},
    types::{ConstructorHead, ConstructorHeadRef, FixedNominalHead, NominalId, Prim, Row, Type},
};
use std::{borrow::Cow, rc::Rc};

/// Combine the scope link and the optional owned witness in one slot.
/// A compact scalar witness shares its admission-time layout with callable
/// values; the ID is just a value, so nothing survives the final owner.
#[derive(Default)]
pub(super) enum FrameEvidence {
    #[default]
    None,
    Inherited(usize),
    Compact(Rc<CallableDescriptor>, EvidenceId),
    Structural(Box<Instances>),
}

impl FrameEvidence {
    /// An inherited VM capture names the exact source application frame.
    /// Presence is checked without inferring a type from a runtime value.
    pub(super) fn owns_type(&self, owner: crate::hir::ExprId, variable: u32) -> bool {
        match self {
            Self::Compact(descriptor, _) if descriptor.body == owner => {
                self.compact_type(variable).is_some()
            }
            Self::Structural(instance) => instance.types.get(&variable).is_some(),
            _ => false,
        }
    }

    pub(super) fn owns_row(&self, variable: u32) -> bool {
        self.instance()
            .is_some_and(|instance| instance.rows.get(&variable).is_some())
    }

    pub(super) fn owns_head(&self, owner: crate::hir::ExprId, head: u32) -> bool {
        match self {
            Self::Compact(descriptor, _) if descriptor.body == owner => self.head(head).is_some(),
            Self::Structural(instance) => instance.constructors.get(&head).is_some(),
            _ => false,
        }
    }

    pub(super) fn scope(&self, own: usize) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Inherited(index) => Some(*index),
            Self::Compact(..) | Self::Structural(_) => Some(own),
        }
    }

    pub(super) fn inherited(scope: Option<usize>) -> Self {
        scope.map_or(Self::None, Self::Inherited)
    }

    fn instance(&self) -> Option<&Instances> {
        match self {
            Self::Structural(inner) => Some(inner),
            _ => None,
        }
    }

    pub(super) fn compact_type(&self, variable: u32) -> Option<Prim> {
        let Self::Compact(descriptor, evidence) = self else {
            return None;
        };
        let EvidencePlan::Compact(plan) = descriptor.evidence else {
            unreachable!("compact evidence holds its admitted layout")
        };
        plan.resolve(*evidence, variable)
    }

    fn head(&self, variable: u32) -> Option<&ConstructorHead> {
        match self {
            Self::Compact(descriptor, evidence) => {
                let EvidencePlan::Compact(plan) = descriptor.evidence else {
                    unreachable!("compact evidence holds its admitted layout")
                };
                plan.head(*evidence, variable)
            }
            Self::Structural(instance) => instance.constructors.get(&variable).map(|e| &e.value),
            _ => None,
        }
    }
}

impl Eval<'_> {
    #[inline]
    pub(super) fn type_scope(&self, frame: usize) -> Option<usize> {
        self.frames[frame].evidence.scope(frame)
    }
}

#[derive(Default)]
pub(super) struct Instances {
    types: resources::TrackedMap<u32, OwnedEvidence<Type>>,
    rows: resources::TrackedMap<u32, OwnedEvidence<RowInstance>>,
    constructors: resources::TrackedMap<u32, OwnedEvidence<ConstructorHead>>,
    _header: Option<resources::MemoryReservation>,
}

struct OwnedEvidence<T> {
    value: T,
    _payload: resources::MemoryReservation,
}

impl Instances {
    pub(super) fn into_frame(mut self) -> NumericResult<Box<Self>> {
        self._header = Some(resources::reserve_for::<Self>(1)?);
        Ok(Box::new(self))
    }

    fn capture_type(&mut self, id: u32, actual: &Type) -> NumericResult<()> {
        if self.types.get(&id).is_none() {
            self.types.prepare(&id)?;
            let memory = resources::reserve(type_heap_bytes(actual)?)?;
            self.types.try_insert(
                id,
                OwnedEvidence {
                    value: actual.clone(),
                    _payload: memory,
                },
            )?;
        }
        Ok(())
    }

    fn capture_constructor(
        &mut self,
        id: u32,
        actual: ConstructorHeadRef<'_>,
    ) -> NumericResult<()> {
        if self.constructors.get(&id).is_none() {
            self.constructors.prepare(&id)?;
            let bytes = match actual {
                ConstructorHeadRef::Result(err) | ConstructorHeadRef::ActRes(err) => {
                    size_of::<Type>()
                        .checked_add(type_heap_bytes(err)?)
                        .ok_or(resources::TRACKED_MEMORY_LIMIT)?
                }
                ConstructorHeadRef::Named(name) => name.name.len(),
                ConstructorHeadRef::NamedFixed(name, before, after) => {
                    let mut bytes = EvidenceBytes::default();
                    bytes.slots::<FixedNominalHead>(1)?;
                    bytes.add(name.name.len())?;
                    bytes.slots::<Type>(before.len() + after.len())?;
                    for fixed in before.iter().chain(after) {
                        bytes.add(type_heap_bytes(fixed)?)?;
                    }
                    bytes.0
                }
                _ => 0,
            };
            let memory = resources::reserve(bytes)?;
            self.constructors.try_insert(
                id,
                OwnedEvidence {
                    value: actual.owned(),
                    _payload: memory,
                },
            )?;
        }
        Ok(())
    }

    fn capture_row(&mut self, id: u32, fixed: &Row, actual: &Row) -> NumericResult<()> {
        if self
            .rows
            .get(&id)
            .is_some_and(|old| old.value.residual.tail.is_none() || actual.tail.is_some())
        {
            return Ok(());
        }
        self.rows.prepare(&id)?;
        let wanted = |name: &str| !fixed.fields.iter().any(|(field, _)| field == name);
        let mut bytes = EvidenceBytes::default();
        bytes.slots::<String>(actual.fields.len())?;
        bytes.slots::<String>(fixed.fields.len())?;
        let mut count = 0;
        for (name, ty) in &actual.fields {
            bytes.add(name.len())?; // input interleaving
            if wanted(name) {
                count += 1;
                bytes.slots::<(String, Type)>(1)?;
                bytes.add(name.len())?;
                bytes.add(type_heap_bytes(ty)?)?;
            }
        }
        for (name, _) in &fixed.fields {
            bytes.add(name.len())?;
        }
        let memory = resources::reserve(bytes.0)?;
        let mut fields = evidence_slots(count)?;
        fields.extend(
            actual
                .fields
                .iter()
                .filter(|(name, _)| wanted(name))
                .cloned(),
        );
        let mut order = evidence_slots(actual.fields.len())?;
        order.extend(actual.fields.iter().map(|(name, _)| name.clone()));
        let mut fixed_names = evidence_slots(fixed.fields.len())?;
        fixed_names.extend(fixed.fields.iter().map(|(name, _)| name.clone()));
        self.rows.try_insert(
            id,
            OwnedEvidence {
                _payload: memory,
                value: RowInstance {
                    residual: Row {
                        fields,
                        tail: actual.tail,
                    },
                    order,
                    fixed: fixed_names,
                },
            },
        )
    }
}

fn evidence_slots<T>(count: usize) -> NumericResult<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| resources::TRACKED_MEMORY_LIMIT)?;
    Ok(values)
}

#[derive(Default)]
struct EvidenceBytes(usize);

impl EvidenceBytes {
    fn add(&mut self, bytes: usize) -> NumericResult<()> {
        self.0 = self
            .0
            .checked_add(bytes)
            .ok_or(resources::TRACKED_MEMORY_LIMIT)?;
        Ok(())
    }

    fn slots<T>(&mut self, count: usize) -> NumericResult<()> {
        self.add(
            count
                .checked_mul(size_of::<T>())
                .ok_or(resources::TRACKED_MEMORY_LIMIT)?,
        )
    }

    fn type_node(&mut self, node: &Type) -> NumericResult<()> {
        match node {
            Type::Seq(_)
            | Type::Optional(_)
            | Type::Action(_)
            | Type::Table(_)
            | Type::ApplyCtor(..) => self.slots::<Type>(1),
            Type::Dict(..) | Type::Fun(..) | Type::Result(..) => self.slots::<Type>(2),
            Type::Tuple(items) => self.slots::<Type>(items.len()),
            Type::Nominal(id) => self.add(id.name.len()),
            Type::Applied(id, args) => {
                self.add(id.name.len())?;
                self.slots::<Type>(args.len())
            }
            Type::Record(row) => {
                self.slots::<(String, Type)>(row.fields.len())?;
                for (name, _) in &row.fields {
                    self.add(name.len())?;
                }
                Ok(())
            }
            Type::Constructor(head) => {
                self.slots::<ConstructorHead>(1)?;
                match head.as_ref() {
                    ConstructorHead::Result(_) | ConstructorHead::ActRes(_) => {
                        self.slots::<Type>(1)
                    }
                    ConstructorHead::Named(owner) => self.add(owner.name.len()),
                    ConstructorHead::NamedFixed(head) => {
                        self.slots::<FixedNominalHead>(1)?;
                        self.add(head.owner.name.len())?;
                        self.slots::<Type>(head.fixed.len())
                    }
                    _ => Ok(()),
                }
            }
            Type::Var(_) | Type::Prim(_) | Type::Never => Ok(()),
        }
    }
}

/// Excludes the inline root `Type` slot, reserved by the caller.
pub(in crate::hir_eval) fn type_heap_bytes(ty: &Type) -> NumericResult<usize> {
    let mut bytes = EvidenceBytes::default();
    match ty.find_map(|node| bytes.type_node(node).err()) {
        Some(reason) => Err(reason),
        None => Ok(bytes.0),
    }
}

struct RowInstance {
    /// Only tail-owned fields may supply field types to the output occurrence.
    residual: crate::types::Row,
    /// Preserve the checked input's interleaving of required and extra fields.
    order: Vec<String>,
    fixed: Vec<String>,
}

pub(super) fn dynamic_schema_operation(op: CoreOp) -> bool {
    matches!(
        op,
        CoreOp::TableFrom
            | CoreOp::TableRows
            | CoreOp::Aggregate
            | CoreOp::GroupedReduce
            | CoreOp::Extend
            | CoreOp::Cartesian
            | CoreOp::CsvRead
            | CoreOp::CsvDecode
    )
}
pub(super) fn fit_instance(
    pattern: &Type,
    actual: &Type,
    instances: &mut Option<Instances>,
    payload_at: &impl Fn(&NominalId) -> Option<usize>,
) -> NumericResult<()> {
    match (pattern, actual) {
        (Type::Var(i), t) if !matches!(t, Type::Var(_) | Type::Constructor(_)) => instances
            .get_or_insert_with(Instances::default)
            .capture_type(*i, t)?,
        (Type::ApplyCtor(id, item), actual) => {
            if let Some((head, payload)) = actual.constructor_parts(payload_at) {
                if head != ConstructorHeadRef::Var(*id) {
                    instances
                        .get_or_insert_with(Instances::default)
                        .capture_constructor(*id, head)?;
                }
                fit_instance(item, payload, instances, payload_at)?;
            }
        }
        (Type::Constructor(a), Type::Constructor(b)) => match (a.as_ref(), b.as_ref()) {
            (ConstructorHead::Var(id), actual) if actual != &ConstructorHead::Var(*id) => {
                instances
                    .get_or_insert_with(Instances::default)
                    .capture_constructor(*id, actual.borrowed())?;
            }
            (ConstructorHead::Result(a), ConstructorHead::Result(b))
            | (ConstructorHead::ActRes(a), ConstructorHead::ActRes(b)) => {
                fit_instance(a, b, instances, payload_at)?;
            }
            (ConstructorHead::NamedFixed(a), ConstructorHead::NamedFixed(b))
                if a.owner == b.owner && a.position == b.position =>
            {
                for (p, t) in a.fixed.iter().zip(&b.fixed) {
                    fit_instance(p, t, instances, payload_at)?;
                }
            }
            _ => {}
        },
        (Type::Seq(a), Type::Seq(b))
        | (Type::Table(a), Type::Table(b))
        | (Type::Optional(a), Type::Optional(b))
        | (Type::Action(a), Type::Action(b)) => fit_instance(a, b, instances, payload_at)?,
        (Type::Dict(a, b), Type::Dict(c, d))
        | (Type::Fun(a, b), Type::Fun(c, d))
        | (Type::Result(a, b), Type::Result(c, d)) => {
            fit_instance(a, c, instances, payload_at)?;
            fit_instance(b, d, instances, payload_at)?;
        }
        (Type::Applied(a, args), Type::Applied(b, actual))
            if a == b && args.len() == actual.len() =>
        {
            for (arg, actual) in args.iter().zip(actual) {
                fit_instance(arg, actual, instances, payload_at)?;
            }
        }
        (Type::Tuple(a), Type::Tuple(b)) => {
            for (a, b) in a.iter().zip(b) {
                fit_instance(a, b, instances, payload_at)?;
            }
        }
        (Type::Record(a), Type::Record(b)) => {
            if let Some(tail) = a.tail {
                // An identical unresolved tail is not additional evidence.
                if b.tail != Some(tail)
                    || b.fields
                        .iter()
                        .any(|(name, _)| !a.fields.iter().any(|(fixed, _)| fixed == name))
                {
                    instances
                        .get_or_insert_with(Instances::default)
                        .capture_row(tail, a, b)?;
                }
            }
            for (n, a) in &a.fields {
                if let Some((_, b)) = b.fields.iter().find(|(m, _)| m == n) {
                    fit_instance(a, b, instances, payload_at)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}
pub(in crate::hir_eval) fn fun_arg(mut sig: &Type, i: usize) -> Option<&Type> {
    for _ in 0..i {
        if let Type::Fun(_, next) = sig {
            sig = next
        } else {
            return None;
        }
    }
    if let Type::Fun(arg, _) = sig {
        Some(arg)
    } else {
        None
    }
}
pub(super) fn callable_lift(op: CoreOp, operands: &[Type]) -> NumericResult<Option<LiftMode>> {
    let Some(arity) = op.lift_arity() else {
        return Ok(None);
    };
    if operands.len() != arity {
        return Err("invalid typed lifting argument count");
    }
    if operands.iter().any(|ty| matches!(ty, Type::Var(_))) {
        return Err("numeric lift shape is unresolved at indirect application");
    }
    LiftMode::for_operands(&operands[0], operands.get(1)).map(Some)
}
pub(in crate::hir_eval) fn inner_type(t: &Type) -> &Type {
    if let Type::Seq(x) = t {
        x
    } else {
        t.array_element().unwrap_or(t)
    }
}
pub(super) fn result_type(mut t: &Type, n: usize) -> &Type {
    for _ in 0..n {
        if let Type::Fun(_, r) = t {
            t = r
        } else {
            break;
        }
    }
    t
}

pub(super) enum ContextualMethod {
    Native(CoreOp),
    Ordered(NominalId),
    Source(crate::resolve::SymbolId),
}

fn needs_lexical_instance(ty: &Type) -> bool {
    ty.find_map(Type::variable_id).is_some()
}

impl Eval<'_> {
    /// Resolve a checked method from lexically supplied constructor evidence.
    /// There is no runtime instance search or inspection of operand values.
    pub(super) fn contextual_method(
        &self,
        op: CoreOp,
        mut head: u32,
        env: usize,
    ) -> Option<ContextualMethod> {
        let form = ContextForm::evidence_form(op)?;
        let mut cursor = self.type_scope(env);
        for _ in 0..64 {
            let frame = &self.frames[cursor?];
            cursor = frame
                .parent
                .as_ref()
                .and_then(super::LexicalEnv::linked_frame)
                .and_then(|p| self.type_scope(p));
            let Some(witness) = frame.evidence.head(head) else {
                continue;
            };
            let kind = match witness {
                ConstructorHead::Var(next) => {
                    head = *next;
                    continue;
                }
                ConstructorHead::Optional => ContextKind::Optional,
                ConstructorHead::Seq => ContextKind::Sequence,
                ConstructorHead::Action => ContextKind::Action,
                ConstructorHead::Result(_) => ContextKind::Result,
                ConstructorHead::ActRes(_) => ContextKind::ActRes,
                ConstructorHead::ActOpt => ContextKind::ActOpt,
                ConstructorHead::Named(_) | ConstructorHead::NamedFixed(_) => {
                    let owner = match witness {
                        ConstructorHead::Named(owner) => owner,
                        ConstructorHead::NamedFixed(head) => &head.owner,
                        _ => unreachable!(),
                    };
                    if form.collects() && self.p.ordered_effects.contains_key(owner) {
                        return Some(ContextualMethod::Ordered(owner.clone()));
                    }
                    let role = ContextMethod::from_form(form)?;
                    return self
                        .p
                        .contextual_methods
                        .get(&(owner.clone(), role))
                        .copied()
                        .map(ContextualMethod::Source);
                }
            };
            return form.builtin_kernel(kind).map(ContextualMethod::Native);
        }
        None
    }

    /// Borrow checked types that dispatch only reads. Closed types are
    /// independent of the active evidence, even within a polymorphic frame.
    pub(super) fn type_for_dispatch<'ty>(&self, ty: &'ty Type, env: usize) -> Cow<'ty, Type> {
        if self.type_scope(env).is_none() || !needs_lexical_instance(ty) {
            Cow::Borrowed(ty)
        } else {
            Cow::Owned(self.type_at(ty, env))
        }
    }

    pub(super) fn type_at(&self, ty: &Type, env: usize) -> Type {
        use super::measure::Event;
        self.record(Event::TypeQuery);
        fn witness<'a>(
            e: &'a Eval<'_>,
            mut wanted: u32,
            mut scope: Option<usize>,
            mut steps: usize,
        ) -> (Option<&'a ConstructorHead>, Option<usize>, usize, u32) {
            while let Some(i) = scope {
                if steps == 0 {
                    break;
                }
                steps -= 1;
                let frame = &e.frames[i];
                scope = frame
                    .parent
                    .as_ref()
                    .and_then(super::LexicalEnv::linked_frame)
                    .and_then(|p| e.type_scope(p));
                let Some(witness) = frame.evidence.head(wanted) else {
                    continue;
                };
                e.record(Event::TypeEvidence);
                match witness {
                    ConstructorHead::Var(next) => wanted = *next,
                    other => return (Some(other), scope, steps, wanted),
                }
            }
            (None, scope, steps, wanted)
        }

        fn subst(e: &Eval<'_>, ty: &Type, scope: Option<usize>, fuel: usize) -> Type {
            if scope.is_none() || fuel == 0 {
                return ty.clone();
            }
            let recur = |t: &Type| subst(e, t, scope, fuel - 1);
            match ty {
                Type::Var(id) => {
                    let mut cursor = scope;
                    while let Some(i) = cursor {
                        let frame = &e.frames[i];
                        if let Some(primitive) = frame.evidence.compact_type(*id) {
                            e.record(Event::TypeEvidence);
                            return Type::Prim(primitive);
                        }
                        if let Some(t) = frame.evidence.instance().and_then(|i| i.types.get(id)) {
                            e.record(Event::TypeEvidence);
                            return subst(
                                e,
                                &t.value,
                                frame
                                    .parent
                                    .as_ref()
                                    .and_then(super::LexicalEnv::linked_frame)
                                    .and_then(|p| e.type_scope(p)),
                                fuel - 1,
                            );
                        }
                        cursor = frame
                            .parent
                            .as_ref()
                            .and_then(super::LexicalEnv::linked_frame)
                            .and_then(|p| e.type_scope(p));
                    }
                    ty.clone()
                }
                Type::ApplyCtor(id, item) => {
                    let value = recur(item);
                    let (head, cursor, steps, wanted) = witness(e, *id, scope, fuel);
                    match head {
                        Some(ConstructorHead::Result(err)) => {
                            Type::Result(Box::new(value), Box::new(subst(e, err, cursor, steps)))
                        }
                        Some(ConstructorHead::ActRes(err)) => {
                            Type::actres(subst(e, err, cursor, steps), value)
                        }
                        Some(ConstructorHead::NamedFixed(head)) => {
                            let mut args = Vec::with_capacity(head.fixed.len() + 1);
                            args.extend(
                                head.fixed[..head.position]
                                    .iter()
                                    .map(|ty| subst(e, ty, cursor, steps)),
                            );
                            args.push(value);
                            args.extend(
                                head.fixed[head.position..]
                                    .iter()
                                    .map(|ty| subst(e, ty, cursor, steps)),
                            );
                            Type::Applied(head.owner.clone(), args)
                        }
                        Some(head) => head.clone().apply(value),
                        None => Type::ApplyCtor(wanted, Box::new(value)),
                    }
                }
                Type::Constructor(head) => Type::Constructor(Box::new(match head.as_ref() {
                    ConstructorHead::Var(id) => {
                        let (head, cursor, steps, wanted) = witness(e, *id, scope, fuel);
                        head.map(|head| head.map_fixed(|ty| subst(e, ty, cursor, steps)))
                            .unwrap_or(ConstructorHead::Var(wanted))
                    }
                    head => head.map_fixed(recur),
                })),
                Type::Seq(t) => Type::Seq(Box::new(recur(t))),
                Type::Table(t) => Type::Table(Box::new(recur(t))),
                Type::Optional(t) => Type::Optional(Box::new(recur(t))),
                Type::Action(t) => Type::Action(Box::new(recur(t))),
                Type::Tuple(ts) => Type::Tuple(ts.iter().map(recur).collect()),
                Type::Fun(a, b) => Type::Fun(Box::new(recur(a)), Box::new(recur(b))),
                Type::Result(a, b) => Type::Result(Box::new(recur(a)), Box::new(recur(b))),
                Type::Dict(a, b) => Type::Dict(Box::new(recur(a)), Box::new(recur(b))),
                Type::Applied(owner, args) => {
                    Type::Applied(owner.clone(), args.iter().map(recur).collect())
                }
                Type::Record(r) => {
                    let mut r = r.clone();
                    for (_, t) in &mut r.fields {
                        *t = recur(t);
                    }
                    let mut cursor = scope;
                    let mut steps = fuel;
                    while let (Some(tail), Some(i)) = (r.tail, cursor) {
                        if steps == 0 {
                            break;
                        }
                        steps -= 1;
                        let frame = &e.frames[i];
                        cursor = frame
                            .parent
                            .as_ref()
                            .and_then(super::LexicalEnv::linked_frame)
                            .and_then(|p| e.type_scope(p));
                        let Some(witness) =
                            frame.evidence.instance().and_then(|i| i.rows.get(&tail))
                        else {
                            continue;
                        };
                        e.record(Event::TypeEvidence);
                        let witness = &witness.value;
                        let preserve_interleaving = witness
                            .fixed
                            .iter()
                            .all(|fixed| r.fields.iter().any(|(name, _)| fixed == name));
                        for (name, t) in &witness.residual.fields {
                            if !r.fields.iter().any(|(existing, _)| existing == name) {
                                r.fields.push((name.clone(), subst(e, t, cursor, steps)));
                            }
                        }
                        if preserve_interleaving {
                            // Existing columns retain their checked input order; fields
                            // introduced by this expression follow in declaration order.
                            r.fields.sort_by_key(|(name, _)| {
                                witness
                                    .order
                                    .iter()
                                    .position(|original| original == name)
                                    .unwrap_or(usize::MAX)
                            });
                        }
                        r.tail = witness.residual.tail;
                    }
                    Type::Record(r)
                }
                _ => ty.clone(),
            }
        }
        subst(self, ty, self.type_scope(env), 64)
    }
    pub(super) fn specialize_fun(&self, v: V, ty: &Type, env: usize) -> V {
        if matches!(&v, V::Fun(_)) && matches!(ty, Type::Fun(..) | Type::Var(_)) {
            Self::specialize_result(v, self.type_at(ty, env))
        } else {
            v
        }
    }

    /// No lexical frame is needed after the checked instance has been resolved.
    pub(super) fn specialize_result(v: V, ty: Type) -> V {
        if let V::Fun(f) = v {
            if matches!(&ty, Type::Fun(..)) && f.instance.as_ref() != Some(&ty) {
                let mut f = Rc::unwrap_or_clone(f);
                f.instance = Some(ty);
                return V::Fun(Rc::new(f));
            }
            V::Fun(f)
        } else {
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir_eval::resources::{available_memory, enter, ResourcePolicy, RuntimeOptions},
        types::Prim,
    };

    fn scope(cap: usize) -> resources::Scope {
        enter(RuntimeOptions {
            resources: ResourcePolicy {
                max_memory: cap,
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn dispatch_instantiation_detects_nested_type_row_and_constructor_variables() {
        let z = Type::Prim(Prim::Z);
        let record = |field, tail| {
            Type::Record(Row {
                fields: vec![("field".into(), field)],
                tail,
            })
        };
        let wrap = |item| Type::actres(z.clone(), Type::Optional(Box::new(item)));
        assert!(!needs_lexical_instance(&wrap(record(z.clone(), None))));
        assert!(needs_lexical_instance(&wrap(record(Type::Var(1), None))));
        assert!(needs_lexical_instance(&wrap(record(z.clone(), Some(2)))));
        assert!(needs_lexical_instance(&wrap(record(
            Type::ApplyCtor(3, Box::new(Type::Prim(Prim::Z))),
            None
        ))));
    }

    #[test]
    fn constructor_evidence_reserves_the_fixed_result_error_once() {
        let _scope = scope(10_000);
        let before = available_memory();
        let actual = Type::Result(
            Box::new(Type::Prim(Prim::Z)),
            Box::new(Type::Record(Row {
                fields: vec![("field".repeat(200), Type::Prim(Prim::S))],
                tail: None,
            })),
        );
        let template = Type::ApplyCtor(1, Box::new(Type::Prim(Prim::Z)));
        let mut instances = None;
        fit_instance(&template, &actual, &mut instances, &|_| None).unwrap();
        let after = available_memory();
        assert!(before - after >= 1_000);
        fit_instance(&template, &actual, &mut instances, &|_| None).unwrap();
        assert_eq!(available_memory(), after);
        drop(instances);
        assert_eq!(available_memory(), before);
    }

    #[test]
    fn substitution_owns_nested_payload_and_repeated_fit_does_not_recharge() {
        let cap = 10_000;
        let _scope = scope(cap);
        let actual = Type::Seq(Box::new(Type::Record(Row {
            fields: vec![("f".repeat(2000), Type::Prim(Prim::Z))],
            tail: None,
        })));
        let mut instances = None;
        fit_instance(&Type::Var(1), &actual, &mut instances, &|_| None).unwrap();
        let remaining = available_memory();
        assert!(cap - remaining >= 2_000);
        fit_instance(&Type::Var(1), &actual, &mut instances, &|_| None).unwrap();
        assert_eq!(available_memory(), remaining);
        let frame = instances.unwrap().into_frame().unwrap();
        assert_eq!(
            frame.types.get(&1).map(|witness| &witness.value),
            Some(&actual)
        );
        assert!(available_memory() < remaining);
        drop(frame);
        assert_eq!(available_memory(), cap);
    }

    #[test]
    fn closed_row_replacement_retains_input_order_and_its_own_payload() {
        let cap = 10_000;
        let _scope = scope(cap);
        let z = Type::Prim(Prim::Z);
        let a = "a".repeat(200);
        let b = "b".repeat(250);
        let pattern = Type::Record(Row {
            fields: vec![(a.clone(), z.clone())],
            tail: Some(1),
        });
        let input = |tail| {
            Type::Record(Row {
                fields: vec![(b.clone(), z.clone()), (a.clone(), z.clone())],
                tail,
            })
        };
        let mut instances = None;
        fit_instance(&pattern, &input(Some(2)), &mut instances, &|_| None).unwrap();
        let remaining = available_memory();
        assert!(cap - remaining >= 900); // input order, fixed key and residual labels
        fit_instance(&pattern, &input(None), &mut instances, &|_| None).unwrap();
        let instance = instances.unwrap();
        assert_eq!(available_memory(), remaining);
        let row = &instance.rows.get(&1).unwrap().value;
        assert_eq!(row.order, [b.clone(), a]);
        assert_eq!(row.residual.fields, [(b, z)]);
        assert_eq!(row.residual.tail, None);
        drop(instance);
        assert_eq!(available_memory(), cap);
    }

    #[test]
    fn rejected_evidence_capture_releases_partial_capacity_with_its_owner() {
        let cap = 512;
        let _scope = scope(cap);
        let actual = Type::Record(Row {
            fields: vec![("f".repeat(2000), Type::Prim(Prim::Z))],
            tail: None,
        });
        let mut instances = None;
        assert_eq!(
            fit_instance(&Type::Var(1), &actual, &mut instances, &|_| None),
            Err(resources::TRACKED_MEMORY_LIMIT)
        );
        assert!(instances.as_ref().unwrap().types.get(&1).is_none());
        drop(instances);
        assert_eq!(available_memory(), cap);
    }
}
