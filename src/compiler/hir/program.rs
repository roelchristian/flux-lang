use super::{ConstructorDef, Definition, ExprId, ExprNode, TableSchema};
use crate::{
    resolve::SymbolId,
    types::{NominalId, Row, Type},
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fmt,
    rc::Rc,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum NominalLayout {
    Closed(Rc<TableSchema>),
    Parametric { params: Vec<u32>, template: Row },
}

impl NominalLayout {
    pub(super) fn checked(params: &[u32], template: &Row) -> Option<Self> {
        let mut names = std::collections::HashSet::new();
        if template.tail.is_some()
            || !template.fields.iter().all(|(name, field)| {
                names.insert(name)
                    && field
                        .find_map(|ty| match ty {
                            Type::Var(v) if !params.contains(v) => Some(()),
                            ty if ty
                                .constructor_variable_id()
                                .is_some_and(|id| !params.contains(&id)) =>
                            {
                                Some(())
                            }
                            Type::Record(row) if row.tail.is_some() => Some(()),
                            _ => None,
                        })
                        .is_none()
            })
        {
            return None;
        }
        Some(if params.is_empty() {
            Self::Closed(Rc::new(TableSchema::Named(template.fields.clone())))
        } else {
            Self::Parametric {
                params: params.to_vec(),
                template: template.clone(),
            }
        })
    }

    fn instance(&self, args: &[Type]) -> Option<Rc<TableSchema>> {
        match self {
            Self::Closed(layout) if args.is_empty() => Some(layout.clone()),
            Self::Parametric { params, template } => Some(Rc::new(TableSchema::Named(
                template.instantiate(params, args)?.fields,
            ))),
            _ => None,
        }
    }
}

/// Produced by independent admission, never supplied by the source checker.
pub(crate) struct EarlyCallables {
    pub(crate) positions: Vec<(usize, usize)>,
    pub(crate) symbols: HashSet<SymbolId>,
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
pub(crate) enum CaptureSite {
    Expression(ExprId),
    CallableBody(ExprId),
}

pub(super) type PreciseCaptures = HashMap<CaptureSite, Box<[SymbolId]>>;

#[derive(Clone)]
pub struct HirProgram {
    pub arena: Vec<ExprNode>,
    pub constructors: HashMap<SymbolId, ConstructorDef>,
    /// Checked template parameters, in the lexical sum type's argument order.
    pub(super) constructor_parameters: HashMap<SymbolId, Vec<u32>>,
    pub(super) nominal_schemas: HashMap<NominalId, NominalLayout>,
    pub(crate) ordered_effects:
        std::collections::BTreeMap<NominalId, crate::core::operation::OrderedEffectCarrier>,
    pub(crate) contextual_methods:
        std::collections::BTreeMap<(NominalId, crate::core::operation::ContextMethod), SymbolId>,
    pub(super) nominal_constructor_positions:
        std::collections::BTreeMap<NominalId, std::collections::BTreeSet<usize>>,
    pub(crate) nominal_payload_positions: std::collections::BTreeMap<NominalId, usize>,
    pub(super) standard_constructors: HashMap<(String, String), SymbolId>,
    /// Dependency order. All function symbols in a group are introduced before any initializer.
    pub groups: Vec<Vec<Definition>>,
    pub entry: Option<ExprId>,
    pub(super) effect_contracts: HashMap<SymbolId, super::EffectContract>,
    pub(super) shape_contracts: HashMap<SymbolId, crate::core::shape::Contract>,
    /// Derived by admission for the exact arena. Public raw HIR may be
    /// edited after lowering or cloning, so every admission refreshes it.
    pub(super) root_captures: RefCell<Option<Rc<[bool]>>>,
    pub(super) precise_captures: RefCell<Option<Rc<PreciseCaptures>>>,
    pub(super) early_callables: RefCell<Option<Rc<EarlyCallables>>>,
    /// Candidate closed-record slots, rechecked against materialized labels.
    pub(super) record_slots: RefCell<Option<Rc<[u32]>>>,
    /// One immutable cache shared by clones of the same admitted graph.
    pub(super) callable_descriptors: RefCell<Option<Rc<super::callable::CallableDescriptors>>>,
    pub(super) lexical_slots: RefCell<Option<Rc<super::lexical_slots::LexicalSlots>>>,
    /// Immutable explicit-VM metadata for this admission, never inherited by raw clones.
    pub(crate) vm_plan: crate::hir_eval::VmPlanCache,
}

// Keep the public HIR dump about typed source, not cached admission facts.
impl fmt::Debug for HirProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut dump = f.debug_struct("HirProgram");
        if !self.effect_contracts.is_empty() {
            dump.field("effect_contracts", &self.effect_contracts);
        }
        if !self.shape_contracts.is_empty() {
            dump.field("shape_contracts", &self.shape_contracts);
        }
        if !self.nominal_constructor_positions.is_empty() {
            dump.field(
                "nominal_constructor_positions",
                &self.nominal_constructor_positions,
            );
        }
        if !self.contextual_methods.is_empty() {
            dump.field("contextual_methods", &self.contextual_methods);
            dump.field("nominal_payload_positions", &self.nominal_payload_positions);
        }
        if !self.ordered_effects.is_empty() {
            dump.field("ordered_effects", &self.ordered_effects);
        }
        dump.field("arena", &self.arena)
            .field("constructors", &self.constructors)
            .field("constructor_parameters", &self.constructor_parameters)
            .field("nominal_schemas", &self.nominal_schemas)
            .field("standard_constructors", &self.standard_constructors)
            .field("groups", &self.groups)
            .field("entry", &self.entry)
            .finish()
    }
}
/// Derive a closed table layout without examining runtime values.
pub(super) fn table_schema(
    ty: &Type,
    nominal: impl FnOnce(&Type) -> Option<Rc<TableSchema>>,
) -> Option<Rc<TableSchema>> {
    if let Some(row) = ty.query_row() {
        return table_schema(&Type::Table(Box::new(row.clone())), nominal);
    }
    match ty {
        Type::Action(out) | Type::Result(out, _) | Type::Fun(_, out) => table_schema(out, nominal),
        Type::Table(row) => match row.as_ref() {
            Type::Record(row) if row.tail.is_none() => {
                Some(Rc::new(TableSchema::Named(row.fields.clone())))
            }
            Type::Tuple(fields) => Some(Rc::new(TableSchema::Positional(fields.clone()))),
            ty if ty.nominal_parts().is_some() => nominal(ty),
            _ => None,
        },
        _ => None,
    }
}

impl HirProgram {
    pub(crate) fn action_effect_contracts(&self) -> &HashMap<SymbolId, super::EffectContract> {
        &self.effect_contracts
    }

    pub(crate) fn proved_action_effects(&self, id: super::ExprId) -> Option<Vec<String>> {
        super::effect_requirements::proved_force_labels(self, id)
    }

    pub(crate) fn shape_contracts(&self, id: SymbolId) -> Option<&crate::core::shape::Contract> {
        self.shape_contracts.get(&id)
    }

    pub(crate) fn root_only_capture(&self, id: ExprId) -> bool {
        self.root_captures
            .borrow()
            .as_ref()
            .and_then(|captures| captures.get(id.0))
            .is_some_and(|&safe| safe)
    }

    pub(crate) fn with_capture_plan<T>(
        &self,
        site: CaptureSite,
        run: impl FnOnce(&[SymbolId]) -> T,
    ) -> Option<T> {
        let plans = self.precise_captures.borrow();
        plans.as_ref()?.get(&site).map(|symbols| run(symbols))
    }

    pub fn standard_constructor(&self, owner: &str, name: &str) -> Option<SymbolId> {
        self.standard_constructors
            .get(&(owner.to_owned(), name.to_owned()))
            .copied()
    }
    pub(super) fn nominal_layout(&self, ty: &Type) -> Option<Rc<TableSchema>> {
        let (owner, args) = ty.nominal_parts()?;
        self.nominal_schemas.get(owner)?.instance(args)
    }

    /// Checked field layout without looking at the value or a sample table row.
    pub(crate) fn nominal_row(&self, ty: &Type) -> Option<Row> {
        let (owner, args) = ty.nominal_parts()?;
        match self.nominal_schemas.get(owner)? {
            NominalLayout::Closed(layout) if args.is_empty() => match layout.as_ref() {
                TableSchema::Named(fields) => Some(Row {
                    fields: fields.clone(),
                    tail: None,
                }),
                _ => None,
            },
            NominalLayout::Parametric { params, template } => template.instantiate(params, args),
            _ => None,
        }
    }

    /// Layout witness for a checked callable instance, independent of row values.
    pub(crate) fn instance_schema(&self, ty: &Type) -> Option<Rc<TableSchema>> {
        table_schema(ty, |ty| self.nominal_layout(ty))
    }
    pub(crate) fn lexical_slots(&self) -> Option<Rc<super::lexical_slots::LexicalSlots>> {
        self.lexical_slots.borrow().clone()
    }

    pub(crate) fn early_callables(&self) -> Option<Rc<EarlyCallables>> {
        self.early_callables.borrow().clone()
    }

    pub fn node(&self, id: ExprId) -> &ExprNode {
        &self.arena[id.0]
    }
}
