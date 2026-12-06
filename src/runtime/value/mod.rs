//! Runtime values and operations on their structural representation.
use super::{
    array,
    engine::{Failure, LexicalEnv},
    wide::TrackedWide,
    Exact, Table,
};
use crate::hir_eval::resources::{MemoryReservation, SharedValues};
use crate::{
    hir::{CallableDescriptor, CoreOp, ExprId, TableSchema},
    resolve::SymbolId,
    types::Type,
};
use std::rc::Rc;
mod cells;
mod collections;
mod compare;
// The executable driver also needs to store pending record builders.
pub(in crate::hir_eval) mod record;
pub(in crate::hir_eval) use record::{Record, RecordLayoutScope};
mod text;
pub(in crate::hir_eval) use text::Text;
pub(super) mod depth;
pub(super) mod display;
pub(super) mod presentation;
pub(super) use cells::{check_write_cell, read_cell, read_memory_cell, write_cell};
pub(super) use collections::{
    as_bool, as_seq, collection, column_rows, layout, named, projection, projection_at, wrap,
    wrap_shared, Collection,
};
pub(super) use compare::{
    canonical_key_work, equal, equal_metered, find_key, key_metered, key_with_budget, order,
    order_metered, sort_work, Key, KEY_WORK_LIMIT,
};

#[derive(Clone)]
pub(in crate::hir_eval) enum V {
    Exact(Exact),
    Wide(Rc<TrackedWide>),
    Real(f64),
    Complex([f64; 2]),
    Bool(bool),
    String(Text),
    Char(char),
    Unit,
    Tuple(SharedValues<V>),
    Sequence(SharedValues<V>),
    Dense(Rc<array::Dense>),
    Record(Record),
    Table(Rc<Table>),
    Query(Rc<super::relational::query::Query>),
    Stream(Rc<super::streams::Plan>),
    Lens(Rc<super::records::Path>),
    Dict(SharedValues<(V, V)>),
    Optional(Option<Rc<V>>),
    Variant(Rc<VariantValue>),
    // Keep exceptional provenance off all ordinary numeric/collection values.
    Outcome(Result<Rc<V>, Rc<Failure>>),
    Fun(Rc<Fun>),
    Action(Rc<Action>),
    /// Immutable suspension with its checked Result or Optional carrier.
    ComposedAction(ActionFlavor, Rc<Action>),
}
impl V {
    pub(in crate::hir_eval) fn named_record(fields: SharedValues<(Box<str>, V)>) -> Self {
        Self::Record(fields.into())
    }
}
/// Keep sums off the hot path for ordinary sequence element layouts.
pub(in crate::hir_eval) struct VariantValue {
    pub(in crate::hir_eval) constructor: SymbolId,
    pub(in crate::hir_eval) name: Rc<str>,
    pub(in crate::hir_eval) fields: SharedValues<V>,
    // Maximum traversable aggregate depth rooted at this immutable node.
    pub(in crate::hir_eval) depth: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_eval) enum ActionFlavor {
    Result,
    Optional,
}

impl ActionFlavor {
    pub(in crate::hir_eval) fn display(self) -> &'static str {
        match self {
            Self::Result => "<actres>",
            Self::Optional => "<actopt>",
        }
    }
}

#[derive(Clone)]
pub(in crate::hir_eval) enum Function {
    User {
        descriptor: Rc<CallableDescriptor>,
        env: LexicalEnv,
    },
    Core(CoreOp, Type, Option<Rc<TableSchema>>),
    Constructor(SymbolId, usize),
    Projection(Box<str>, Option<usize>),
    /// Internal checked identity for deriving collect from source traversal.
    Identity,
    /// Invoke the original checked callback and project its sealed carrier.
    OrderedCarrier(Rc<OrderedCarrier>),
    /// Immutable, checked native factors, never a user-authored matrix/record.
    LinearSolver(Rc<crate::hir_eval::math::linear::LinearSolver>),
}

pub(in crate::hir_eval) struct OrderedCarrier {
    pub(in crate::hir_eval) callback: V,
    pub(in crate::hir_eval) input: Type,
    pub(in crate::hir_eval) output: Type,
    pub(in crate::hir_eval) _memory: MemoryReservation,
}

#[derive(Clone, Copy)]
pub(in crate::hir_eval) enum CallableOrigin {
    None,
    Context(ExprId),
    NativeTemplate(ExprId),
}

#[derive(Clone)]
pub(in crate::hir_eval) struct Fun {
    pub(in crate::hir_eval) code: Function,
    pub(in crate::hir_eval) bound: Option<Rc<BoundArgs>>,
    pub(in crate::hir_eval) origin: CallableOrigin,
    pub(in crate::hir_eval) instance: Option<Type>,
}

impl Fun {
    pub(in crate::hir_eval) fn context_origin(&self) -> Option<ExprId> {
        if let CallableOrigin::Context(origin) = self.origin {
            Some(origin)
        } else {
            None
        }
    }
}

/// Immutable argument prefix of a partial application. Retyping a function
/// never replaces or copies this backing: its lease follows the final alias.
pub(in crate::hir_eval) struct BoundArgs {
    pub(in crate::hir_eval) values: Vec<V>,
    // Types come from checked expressions/signatures, never from Value tags.
    pub(in crate::hir_eval) types: Vec<Type>,
    pub(in crate::hir_eval) _memory: MemoryReservation,
}

pub(in crate::hir_eval) fn function(code: Function) -> V {
    function_with_origin(code, CallableOrigin::None)
}

pub(in crate::hir_eval) fn function_with_context(
    code: Function,
    context_origin: Option<ExprId>,
) -> V {
    let origin = context_origin.map_or(CallableOrigin::None, CallableOrigin::Context);
    function_with_origin(code, origin)
}

/// Only a VM capture instruction for an admitted native template supplies this origin.
pub(in crate::hir_eval) fn native_template(
    operation: CoreOp,
    signature: Type,
    schema: Option<Rc<TableSchema>>,
    source: ExprId,
) -> V {
    function_with_origin(
        Function::Core(operation, signature, schema),
        CallableOrigin::NativeTemplate(source),
    )
}

fn function_with_origin(code: Function, origin: CallableOrigin) -> V {
    V::Fun(Rc::new(Fun {
        code,
        bound: None,
        origin,
        instance: None,
    }))
}
#[derive(Clone)]
pub(in crate::hir_eval) struct DataFold {
    pub path: Text,
    pub schema: Rc<TableSchema>,
    pub callback: V,
    pub seed: V,
    pub batch: Type,
    pub accumulator: Type,
    pub until: bool,
}
pub(in crate::hir_eval) enum Action {
    Context(super::engine::Suspension),
    Block { expr: ExprId, env: LexicalEnv },
    IoRead(Text),
    IoWrite(Text, Text),
    IoExists(Text),
    IoPrint(V),
    CsvRead(Text, Option<Rc<TableSchema>>),
    CsvWrite(Text, V),
    DataRead(super::data_exchange::Format, Text, Rc<TableSchema>),
    DataWrite(super::data_exchange::Format, Text, Rc<Table>),
    DataFold(Box<DataFold>),
    Library(CoreOp, Vec<V>),
}
