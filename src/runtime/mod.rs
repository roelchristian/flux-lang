//! Executable core for owned typed HIR. This backend never dispatches on surface AST.

use crate::{
    hir::{CoreOp, HirProgram, LiftMode, Span, TableSchema},
    types::{Prim, Type},
};
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{Signed, ToPrimitive, Zero};
use std::{collections::HashMap, rc::Rc};
mod array;
mod backend;
pub use backend::ExecutionBackend;
mod cancellation;
pub use cancellation::CancellationToken;
#[path = "../stdlib/collections.rs"]
mod collections;
#[path = "../stdlib/combinators.rs"]
mod combinators;
#[path = "../stdlib/data_exchange/mod.rs"]
mod data_exchange;
pub(crate) mod io_budget;
#[path = "../stdlib/joins.rs"]
mod joins;
#[path = "../stdlib/json.rs"]
mod json;
#[path = "../stdlib/math/mod.rs"]
mod math;
#[path = "../stdlib/native/mod.rs"]
mod native;
mod numeric;
mod ordering;
pub(crate) mod phase_detail;
#[path = "../stdlib/records.rs"]
mod records;
#[path = "../stdlib/reduce.rs"]
mod reduction;
mod relational;
#[path = "../stdlib/relations.rs"]
mod relations;
mod resources;
#[path = "../stdlib/streams.rs"]
mod streams;
mod table;
mod traversal;
use array::{packed, sequence as array_sequences};
use numeric::{arithmetic, decimal, plan as numerical_plan, wide};
use table::Table;
use value::display::{inspect, repr};
use wide::Wide;
#[path = "../stdlib/effects.rs"]
mod effects;
pub use crate::csv::{FsInput, OpenedInput, RuntimeInput};
pub use io_budget::{IoLimits, IoMetrics};
#[doc(hidden)]
pub use phase_detail::RuntimePhaseDetail;
pub use resources::{
    FrameLimit, ResourceAllocationEvents, ResourceMemoryBreakdown, ResourcePolicy, RuntimeOptions,
};
pub use value::presentation::PresentationOptions;

// The existing runtime primitives use this facade; their policy and value
// types live in the implementation modules rather than in the dispatch layer.
mod engine;
mod value;
use arithmetic::{
    as_ratio, domain, exact_binary, exact_i128, exact_index, exact_unary, finite, lift, lift_one,
    numeric_identity, numeric_reduce, parse_exact, parse_exact_value, range_with_fuel, rational,
    real_of, scalar_binary, stats, subtract_work, to_exact, Domain, Exact, NumericResult,
    DIV_BY_ZERO, OVERFLOW,
};
#[cfg(feature = "backend-audit")]
#[doc(hidden)]
pub use engine::with_backend_audit_route;
pub(crate) use engine::VmPlanCache;
use engine::{
    error, fun_arg, inner_type, invariant, operation_arity, succeeded, Control, Eval, Failure, R,
};
#[cfg(feature = "backend-audit")]
pub(crate) use engine::{
    execution_api_scope, record_authority_guard, record_cancellation_observed, ExecutionApi,
};
pub use engine::{
    run, run_admitted_in_host, run_admitted_in_host_phase_detail, run_in_host,
    run_in_host_cancellation, run_with_host, run_with_host_cancellation, run_with_host_options,
    run_with_host_resource_metrics, run_with_io, run_with_options, run_with_output, view_entry,
    view_with_host, view_with_host_options, view_with_io, view_with_options, view_with_output,
    EvaluationStats, NumericalMetrics, PresentedOutput, ResourceMetrics, RuntimeLayouts,
    RuntimePhaseReport,
};
pub(crate) use engine::{
    run_execution_measured_prevalidated, run_measured_prevalidated, run_options_prevalidated,
    run_phase_detail_prevalidated, run_phase_measured_prevalidated, run_profiled_prevalidated,
    run_with_host_cancellation_prevalidated, run_with_host_options_prevalidated,
    view_options_prevalidated, view_presented_with_host_options_prevalidated,
    view_timed_with_host_options_prevalidated, view_with_host_options_prevalidated,
};
#[doc(hidden)]
pub use engine::{with_registrum, ExecutionMetrics};
use value::{
    as_bool, as_seq, canonical_key_work, check_write_cell, collection, column_rows, equal,
    equal_metered, find_key, function, key_metered, key_with_budget, layout, named, order,
    order_metered, projection, read_cell, read_memory_cell, sort_work, wrap, wrap_shared,
    write_cell, Action, Collection, Function, Key, VariantValue, KEY_WORK_LIMIT, V,
};

pub(crate) use numeric::plan::describe as describe_numerical_plan;

const COLLECTION_LIMIT: usize = 100_000;

#[cfg(test)]
use arithmetic::{range, wide_standard_deviation};
#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
