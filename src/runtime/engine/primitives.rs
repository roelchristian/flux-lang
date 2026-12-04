//! Dispatch statically checked primitive operations and their operand evidence.
use super::{call_args::CallArgs, evidence::inner_type, measure::Event, Eval};
use crate::{
    core::operation::{ContextForm, ContextMethod, TraversalShape},
    hir::{CoreOp, LiftMode, Span, TableSchema},
    hir_eval::{
        array, array_sequences, as_bool, as_seq, collection, collections, column_rows, combinators,
        data_exchange, decimal, domain, effects, equal_metered, error, exact_index, exact_unary,
        finite, invariant, joins, json, layout, lift, lift_one, math, named, native,
        numeric_reduce, order_metered, ordering, packed, range_with_fuel, real_of, reduction,
        relational, relations, resources, scalar_binary, stats, to_exact, traversal, wide,
        wrap_shared, Action, Collection, Domain, Exact, NumericResult, Table, R, V,
    },
    types::{Prim, Type},
};
use std::{collections::HashMap, rc::Rc};

/// Builtins whose evaluator needs checked input types, not only the result
/// type and lift plan. Direct calls and saturated references share this path.
pub(super) enum WitnessedOp {
    Dense(CoreOp),
    Indexed(CoreOp),
    SequencePairMap,
    AlignedMap,
    Join(CoreOp),
    Relation(CoreOp),
    Combinator(CoreOp),
    Action(CoreOp),
    LinearAlgebra(CoreOp),
    Record(CoreOp),
    Statistica(CoreOp),
    Query(CoreOp),
    Stream(CoreOp),
    DataFold(CoreOp),
    Tabular(CoreOp),
    ArrayOverload(CoreOp, usize),
}

pub(super) fn witnessed_op(op: CoreOp) -> Option<WitnessedOp> {
    Some(if op.action_combinator() {
        WitnessedOp::Action(op)
    } else if array::handles(op) {
        WitnessedOp::Dense(op)
    } else if array_sequences::handles(op) {
        WitnessedOp::Indexed(op)
    } else if op == CoreOp::AlignedMap {
        WitnessedOp::AlignedMap
    } else if op == CoreOp::SequencePairMap {
        WitnessedOp::SequencePairMap
    } else if joins::handles(op) {
        WitnessedOp::Join(op)
    } else if matches!(op, CoreOp::ArrowFold | CoreOp::ArrowFoldUntil) {
        WitnessedOp::DataFold(op)
    } else if op.record_operation() {
        WitnessedOp::Record(op)
    } else if op.lazy_stream() {
        WitnessedOp::Stream(op)
    } else if op.deferred_query() {
        WitnessedOp::Query(op)
    } else if op.grouped_summary()
        || op.tabular_window()
        || matches!(op, CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo)
    {
        WitnessedOp::Tabular(op)
    } else if relations::handles(op) {
        WitnessedOp::Relation(op)
    } else if combinators::handles(op) {
        WitnessedOp::Combinator(op)
    } else if crate::builtins::for_operation(op)
        .and_then(|spec| spec.statistica_family())
        .is_some()
    {
        WitnessedOp::Statistica(op)
    } else if op.is_linear_algebra() {
        WitnessedOp::LinearAlgebra(op)
    } else {
        let index = array::overloaded_operand(op)?;
        WitnessedOp::ArrayOverload(op, index)
    })
}

pub(in crate::hir_eval) fn operation_arity(op: CoreOp, span: Span) -> R<usize> {
    crate::builtins::for_operation(op)
        .map(|m| m.arity)
        .ok_or_else(|| {
            invariant(
                span,
                format!("typed operation {op:?} has no registry identity"),
            )
        })
}

impl Eval<'_> {
    pub(super) fn witnessed_core(
        &mut self,
        op: WitnessedOp,
        args: Vec<V>,
        inputs: &[Type],
        output: &Type,
        schema: Option<&Rc<TableSchema>>,
        span: Span,
    ) -> R<V> {
        let structural = match &op {
            WitnessedOp::ArrayOverload(CoreOp::Fold, _) => Some((ContextMethod::Fold, false)),
            WitnessedOp::Combinator(core) | WitnessedOp::Action(core) => core
                .context_signature()
                .filter(|sig| sig.form.collects())
                .map(|sig| (ContextMethod::Traverse, sig.form == ContextForm::Collect)),
            _ => None,
        };
        if let Some((role, collect)) = structural {
            let selected =
                inputs
                    .last()
                    .and_then(Type::nominal_parts)
                    .and_then(|(owner, arguments)| {
                        let position = *self.p.nominal_payload_positions.get(owner)?;
                        let symbol = *self.p.contextual_methods.get(&(owner.clone(), role))?;
                        Some((symbol, arguments, position))
                    });
            if let Some((symbol, arguments, position)) = selected {
                let item = arguments
                    .get(position)
                    .ok_or_else(|| invariant(span, "missing nominal structural payload"))?;
                let mut args = args;
                let mut types = inputs.to_vec();
                if collect {
                    use crate::hir_eval::value::{function, Function};
                    args.insert(0, function(Function::Identity));
                    types.insert(0, Type::Fun(Box::new(item.clone()), Box::new(item.clone())));
                }
                let callable = self.load(0, symbol, span)?;
                return self.apply_checked(callable, args, Some(types), Some(output.clone()), span);
            }
        }
        match op {
            WitnessedOp::Dense(core) | WitnessedOp::Indexed(core) => {
                self.tick(span)?;
                if args.len() != operation_arity(core, span)? || inputs.len() != args.len() {
                    return Err(invariant(span, "invalid checked array arity"));
                }
                if matches!(op, WitnessedOp::Dense(_)) {
                    array::apply(core, args, inputs, output, self, span)
                } else {
                    array_sequences::apply(core, args, inputs, output, self, span)
                }
            }
            WitnessedOp::AlignedMap => array::aligned::apply(args, inputs, output, self, span),
            WitnessedOp::SequencePairMap => {
                self.tick(span)?;
                let [mapper, left, right]: [V; 3] = args
                    .try_into()
                    .map_err(|_| invariant(span, "invalid checked paired-map arity"))?;
                let [_, Type::Seq(a), Type::Seq(b)] = inputs else {
                    return Err(invariant(span, "missing checked paired-map operands"));
                };
                let Type::Seq(item) = output else {
                    return Err(invariant(span, "missing checked paired-map result type"));
                };
                let left = as_seq(&left).map_err(|why| invariant(span, why))?;
                let right = as_seq(&right).map_err(|why| invariant(span, why))?;
                if left.len() != right.len() {
                    return Err(error(span, "zip requires equal lengths"));
                }
                // Admit the complete mapped buffer before any mapper call.
                // This operation returns only after every call has completed;
                // the ordinary numeric or seedless reducer runs separately.
                resources::SharedValues::try_collect(
                    left.len(),
                    span,
                    left.iter().zip(right).map(|(x, y)| {
                        self.tick(span)?;
                        self.apply_dyadic(&mapper, (x.clone(), a), (y.clone(), b), item, span)
                    }),
                )
                .map(V::Sequence)
            }
            WitnessedOp::Join(core) | WitnessedOp::Relation(core) => {
                if args.len() != operation_arity(core, span)? || inputs.len() != args.len() {
                    return Err(invariant(span, "invalid checked relation arity"));
                }
                if matches!(op, WitnessedOp::Join(_)) {
                    if core == CoreOp::InnerJoin && self.vm_startup_active {
                        return joins::apply_with_key_policy(
                            core, args, inputs, output, schema, self, span, true,
                        );
                    }
                    return joins::apply(core, args, inputs, output, schema, self, span);
                }
                self.tick(span)?;
                let concrete = (core == CoreOp::TableSelect)
                    .then(|| self.p.instance_schema(output))
                    .flatten();
                relations::apply(
                    core,
                    &args,
                    inputs,
                    concrete.as_ref().or(schema),
                    self,
                    span,
                )
            }
            WitnessedOp::Record(core) => {
                self.tick(span)?;
                crate::hir_eval::records::apply(core, &args, inputs, self, span)
            }
            WitnessedOp::Tabular(core) => {
                self.tick(span)?;
                if args.len() != operation_arity(core, span)? || inputs.len() != args.len() {
                    return Err(invariant(span, "invalid checked analytical arity"));
                }
                if core.grouped_summary() {
                    relational::grouping::apply_native(
                        core, &args, inputs, output, schema, self, span,
                    )
                } else if core.tabular_window() {
                    relational::window::apply(core, &args, inputs, output, schema, self, span)
                } else {
                    relational::inspection::apply(core, &args, output, self, span)
                }
            }
            WitnessedOp::DataFold(core) => {
                self.tick(span)?;
                let [V::String(path), seed, callback] = args.as_slice() else {
                    return Err(invariant(
                        span,
                        "checked Arrow fold requires a path, seed and callback",
                    ));
                };
                let [_, accumulator, Type::Fun(_, next)] = inputs else {
                    return Err(invariant(
                        span,
                        "checked Arrow fold is missing callback evidence",
                    ));
                };
                let Type::Fun(batch, _) = next.as_ref() else {
                    return Err(invariant(span, "checked Arrow fold callback is incomplete"));
                };
                let layout = self
                    .p
                    .instance_schema(batch)
                    .ok_or_else(|| invariant(span, "checked Arrow fold batch has no schema"))?;
                Ok(V::Action(Rc::new(Action::DataFold(Box::new(
                    crate::hir_eval::value::DataFold {
                        path: path.clone(),
                        schema: layout,
                        callback: callback.clone(),
                        seed: seed.clone(),
                        batch: batch.as_ref().clone(),
                        accumulator: accumulator.clone(),
                        until: core == CoreOp::ArrowFoldUntil,
                    },
                )))))
            }
            WitnessedOp::Stream(core) => {
                self.tick(span)?;
                if args.len() != operation_arity(core, span)? || inputs.len() != args.len() {
                    return Err(invariant(span, "invalid checked stream arity"));
                }
                crate::hir_eval::streams::apply(core, args, inputs, self, span)
            }
            WitnessedOp::Query(core) => {
                if args.len() != operation_arity(core, span)? || inputs.len() != args.len() {
                    return Err(invariant(span, "invalid checked query arity"));
                }
                relational::query::apply(core, args, inputs, output, schema, self, span)
            }
            WitnessedOp::Combinator(core) => {
                combinators::apply(core, args, inputs, output, self, span)
            }
            WitnessedOp::Action(core) => self.suspend_context(core, args, inputs, output, span),
            WitnessedOp::Statistica(core) => {
                self.tick(span)?;
                if args.len() != operation_arity(core, span)? || inputs.len() != args.len() {
                    return Err(invariant(span, "invalid checked statistical arity"));
                }
                math::statistica::apply(core, &args, inputs, output, self, span)
            }
            WitnessedOp::LinearAlgebra(core) => {
                self.tick(span)?;
                if args.len() != operation_arity(core, span)? || inputs.len() != args.len() {
                    return Err(invariant(span, "invalid checked linear algebra arity"));
                }
                math::linear::apply(core, &args, inputs, self, span)
            }
            WitnessedOp::ArrayOverload(core, index) => {
                if inputs.get(index).and_then(Type::array_element).is_some() {
                    self.tick(span)?;
                    array::apply(core, args, inputs, output, self, span)
                } else if core == CoreOp::Reduce {
                    reduction::apply(&args, inputs, output, self, span)
                } else if core == CoreOp::Fold
                    && matches!(inputs.get(index), Some(Type::ApplyCtor(..)))
                {
                    return Err(invariant(
                        span,
                        "missing admitted structural constructor witness",
                    ));
                } else if let Some((shape, source)) = inputs
                    .get(index)
                    .filter(|_| core == CoreOp::Fold)
                    .and_then(|source| TraversalShape::single(source).map(|shape| (shape, source)))
                {
                    self.tick(span)?;
                    traversal::fold_single(self, &args, (shape, source), output, span)
                } else if core == CoreOp::Map
                    && matches!(
                        inputs.get(index),
                        Some(Type::Optional(_) | Type::Result(..))
                    )
                {
                    let combinator = if matches!(inputs[index], Type::Optional(_)) {
                        CoreOp::OptMap
                    } else {
                        CoreOp::ResMap
                    };
                    combinators::apply(combinator, args, inputs, output, self, span)
                } else {
                    self.core(core, args, output, schema, None, span)
                }
            }
        }
    }

    fn check_core_call(&mut self, op: CoreOp, arity: usize, span: Span) -> R<()> {
        self.tick(span)?;
        if arity != operation_arity(op, span)? {
            return Err(error(span, "invalid typed HIR operator arity"));
        }
        Ok(())
    }

    /// An independently verified VM scalar site has exactly one or two
    /// primitive operands and no collection lifting. It cannot select any of
    /// the generic core's packed, collection, text or host pre-dispatches.
    /// Consume its existing inline storage, but use the same arithmetic,
    /// lifting, charge and error boundaries as the generic core.
    pub(super) fn core_inline_scalar(
        &mut self,
        op: CoreOp,
        args: CallArgs<V>,
        ty: &Type,
        mode: Option<LiftMode>,
        span: Span,
    ) -> R<V> {
        self.check_core_call(op, args.len(), span)?;
        let result = match args {
            CallArgs::Unary([a]) => core_scalar_unary(op, a, ty, mode),
            CallArgs::Binary([a, b]) => self.core_scalar_binary(op, a, b, ty, mode),
            _ => return Err(invariant(span, "invalid verified inline scalar operands")),
        };
        self.record(Event::VmInlineScalarCall);
        result.map_err(|message| error(span, message))
    }

    fn core_scalar_binary(
        &self,
        op: CoreOp,
        a: V,
        b: V,
        ty: &Type,
        mode: Option<LiftMode>,
    ) -> NumericResult<V> {
        use CoreOp::*;
        match op {
            EqualWhole => equal_metered(&a, &b).map(V::Bool),
            Equal | NotEqual => lift(a, b, mode, &|x, y| {
                if matches!((&x, &y), (V::String(_), V::String(_)))
                    || matches!((&x, &y), (V::Wide(_), _) | (_, V::Wide(_)))
                {
                    return equal_metered(&x, &y).map(|same| V::Bool(same == (op == Equal)));
                }
                scalar_binary(op, x, y, inner_type(ty))
            }),
            Lt | Le | Gt | Ge => lift(a, b, mode, &|x, y| {
                if matches!((&x, &y), (V::String(_), V::String(_)))
                    || matches!((&x, &y), (V::Wide(_), _) | (_, V::Wide(_)))
                {
                    return order_metered(&x, &y, &self.fuel).map(|c| {
                        V::Bool(match op {
                            Lt => c.is_lt(),
                            Le => !c.is_gt(),
                            Gt => c.is_gt(),
                            Ge => !c.is_lt(),
                            _ => unreachable!("checked order operation"),
                        })
                    });
                }
                scalar_binary(op, x, y, inner_type(ty))
            }),
            _ => lift(a, b, mode, &|x, y| scalar_binary(op, x, y, inner_type(ty))),
        }
    }

    pub(in crate::hir_eval) fn core(
        &mut self,
        op: CoreOp,
        args: Vec<V>,
        ty: &Type,
        schema: Option<&Rc<TableSchema>>,
        mode: Option<LiftMode>,
        span: Span,
    ) -> R<V> {
        use CoreOp::*;
        self.check_core_call(op, args.len(), span)?;
        if *ty == Type::Prim(Prim::S) {
            match (op, args.as_slice()) {
                (Add, [_, _]) => return native::concatenate(&args, span),
                (Sum, [source]) => {
                    let parts = as_seq(source).map_err(|why| invariant(span, why))?;
                    return native::concatenate(parts, span);
                }
                _ => {}
            }
        }
        if let Some(work) =
            packed::dense_work(&args, mode).map_err(|message| error(span, message))?
        {
            self.charge_work(work, span)?;
            if let Some(result) = packed::binary(op, &args, ty, mode, span)
                .or_else(|| packed::unary(op, &args, ty, mode, span))
            {
                return result;
            }
        }
        if let Some(result) = effects::apply_core(op, &args, ty, span, self.p) {
            return result;
        }
        if let Some(result) = collections::apply(op, &args, ty, schema, self, span) {
            return result;
        }
        if let Some(result) = native::apply_core(op, &args, span, self.p) {
            return result;
        }
        if let Some(result) = json::apply(op, &args, ty, span, self.p) {
            return result;
        }
        // A force may synchronously invoke another authored action. Do not
        // retain the large value-operation match frame across that invocation;
        // its unrelated collection/numeric temporaries consume native bridge
        // headroom even when this operation only needs one action operand.
        // All shared validation, charges and pre-dispatches above still occur
        // in their original order.
        if op == Execute {
            if self.effects == 0 {
                return Err(error(
                    span,
                    "execution is only permitted inside an effect block",
                ));
            }
            let action = match args.into_iter().next().expect("arity checked") {
                V::ComposedAction(_, action) => V::Action(action),
                action => action,
            };
            return self.execute(action, span);
        }
        self.core_value(op, args, ty, schema, mode, span)
    }

    /// Keep value-operation temporaries off the synchronous action-force path.
    /// This is a native operation dispatch boundary, not a backend selection.
    #[inline(never)]
    fn core_value(
        &mut self,
        op: CoreOp,
        args: Vec<V>,
        ty: &Type,
        schema: Option<&Rc<TableSchema>>,
        mode: Option<LiftMode>,
        span: Span,
    ) -> R<V> {
        use CoreOp::*;
        let mut args = args.into_iter();
        let mut a = || args.next().expect("arity checked");
        let fail = |message| error(span, message);
        let result = match op {
            ContextPure | ContextApply | ContextBind | ContextTraverse | ContextCollect => {
                return Err(invariant(
                    span,
                    "unresolved contextual alias in checked HIR",
                ));
            }
            Iterate => {
                let count = wide::iteration_count(&a()).map_err(fail)?;
                let callback = a();
                let mut value = a();
                for _ in 0..count {
                    self.tick(span)?;
                    value =
                        self.apply_unary(callback.clone(), value, ty.clone(), ty.clone(), span)?;
                }
                return Ok(value);
            }
            Equal | NotEqual | EqualWhole | Lt | Le | Gt | Ge | Add | Sub | Mul | Div
            | Quotient | Remainder | Pow | And | Or => {
                self.core_scalar_binary(op, a(), a(), ty, mode)
            }
            Sqrt | Negate | Abs | Not => core_scalar_unary(op, a(), ty, mode),
            IoRead | IoWrite | IoExists | IoPrint | CheckedDiv => {
                return Err(invariant(span, "checked operation has no implementation"))
            }
            AlignedMap
            | SequencePairMap
            | SequenceZipProduct
            | SequenceCartesianProduct
            | ComprehensionEntries
            | Concat
            | Distinct
            | Lookup
            | Zip
            | Cartesian
            | Take
            | Drop
            | Slice
            | Reverse
            | Flatten
            | Transpose
            | Variance
            | Percentile
            | Min
            | Max
            | All
            | Any
            | Fold
            | Scan => {
                return Err(invariant(
                    span,
                    "checked collection operation has no implementation",
                ))
            }
            StatMedian | StatVar | StatVars | StatMad | StatIqr | StatSds | StatSkew | StatKurt
            | StatMode | StatCummin | StatCummax | StatRank | StatCumsum | StatCummean
            | StatCumvar | StatCenter | StatScale | StatStandardize | StatNormalize | StatFreq
            | StatMean | StatDescribe | StatSd | StatQuantile | StatPercentile | StatCov
            | StatCovs | StatCor | StatSpearman | StatWmean | StatWvar | StatWquantile
            | StatHistogram | StatRollsum | StatRollmean | StatRollvar | StatRollmin
            | StatRollmax | StatRollcor | StatLag | StatLead | StatDiff | StatAutocov
            | StatAutocor | StatEwma | DistNormal | DistUniform | DistDuniform
            | DistExponential | DistGamma | DistBeta | DistT | DistChisq | DistF
            | DistBernoulli | DistBinomial | DistPoisson | DistGeometric | DistPdf | DistCdf
            | DistSf | DistQuantile | DistMean | DistVar | RngSeed | RngDerive | RngUint
            | RngReal | RngPerm | RngIndices | RngBootstrap | RngSample | RngSamples
            | RngShuffle | RngPick | RegOls | RegOlsWith | RegWls | RegSimple | RegMultiple
            | InferMeanci | InferMeanciWith | InferTtest | InferWelch | InferPaired
            | InferChisq | InferCorr | InferBootstrap => {
                return Err(invariant(
                    span,
                    "checked statistical operation requires operand evidence",
                ));
            }
            StreamFrom | StreamFlatMap | StreamRange | StreamMap | StreamFilter | StreamTake
            | StreamBatch | StreamWindow | StreamWindowMap | StreamBatchMap | StreamFold
            | StreamFoldWith | StreamCollect | StreamUnfold | StreamIterate | StreamRepeat
            | StreamDrop | StreamTakeWhile | StreamScan | StreamZip | StreamConcat
            | StreamInterleave => {
                return Err(invariant(span, "stream requires checked operand evidence"));
            }
            QueryFrom | QuerySelect | QueryFilter | QuerySort | QuerySortAsc | QuerySortDesc
            | QueryLimit | QueryDistinct | QueryMaterialize | QueryExplain | QueryJoin
            | QueryLeft | QuerySemi | QueryAnti | QueryAggregate | QueryProfile | QueryWindow
            | QueryReshape => {
                return Err(invariant(
                    span,
                    "deferred query requires checked operand evidence",
                ));
            }
            GroupCount | GroupDistinctCount | GroupSum | GroupProduct | GroupMean | GroupMedian
            | GroupQuantile | GroupVariance | GroupSd | GroupMin | GroupMax | GroupFirst
            | GroupLast | GroupAll | GroupAny | GroupCov | GroupCor | WindowRownum | WindowRank
            | WindowDenseRank | WindowLag | WindowLead | WindowCumsum | WindowRollMean
            | TableExplode | TableUnpivot | TablePivot => {
                return Err(invariant(
                    span,
                    "analytical operation requires checked operand evidence",
                ));
            }
            TableSchemaInfo | TableDescribeInfo => {
                return Err(invariant(
                    span,
                    "table inspection requires checked operand evidence",
                ));
            }
            InclusiveScan => {
                let (callback, source) = (a(), a());
                let V::Sequence(source) = source else {
                    return Err(invariant(span, "expected checked inclusive scan sequence"));
                };
                let Type::Seq(item) = ty else {
                    return Err(invariant(span, "expected checked inclusive scan result"));
                };
                if source.len() <= 1 {
                    self.charge_work(source.len(), span)?;
                    return Ok(V::Sequence(source));
                }
                let mut acc = V::Unit;
                let values = resources::SharedValues::try_build(
                    source.len(),
                    source.iter().enumerate().map(|(i, value)| {
                        self.charge_work(1, span)?;
                        acc = if i == 0 {
                            value.clone()
                        } else {
                            self.apply_dyadic(
                                &callback,
                                (acc.clone(), item),
                                (value.clone(), item),
                                item,
                                span,
                            )?
                        };
                        Ok(acc.clone())
                    }),
                    |message| error(span, message),
                )?;
                return Ok(V::Sequence(values));
            }
            Reduce => return Err(invariant(span, "checked reduce requires operand evidence")),
            LinEye | LinDiag | LinTrace | LinNorm | LinFrob | LinDet | LinRank | LinSolve
            | LinInv | LinPow | LinLu | LinQr | LinCholesky | LinLstsq | LinEigvalsh | LinEigh
            | LinEigvalshRange | LinEighRange | LinEigshApply | LinLuSolver | LinQrSolver
            | LinCholeskySolver | CxDot | CxMatMul | CxAdjoint => {
                return Err(invariant(
                    span,
                    "checked linear algebra requires operand evidence",
                ));
            }
            MaterializeSequence => {
                return Err(invariant(span, "unresolved materialization operation"));
            }
            ArrayReshape
            | ArrayForm
            | ArrayShape
            | ArrayRavel
            | ArrayAt
            | ArrayGet
            | ArrayBindVector
            | ArrayMap
            | ArrayZip
            | ArrayOuter
            | ArrayRankMap
            | ArrayScan
            | ArrayWindows
            | SequenceWindowMap
            | PrefixWindowMap
            | SuffixWindowMap
            | SequenceBlockMap
            | ArraySelect
            | ArrayGrade
            | ArrayPermute
            | ArrayAxes
            | ArraySection
            | ArrayReduce
            | ArrayFold
            | ArrayScanAxis
            | ArrayInclusiveScanAxis
            | ArraySumAxis
            | ArraySumAxes
            | ArrayDot
            | ArrayMatMul
            | ArrayDiag
            | ArrayRankPair
            | ArrayRankMany
            | ArrayCartesianMany
            | ArrayStack
            | ArrayReduceAxes
            | ArrayFoldAxes
            | ArrayContract
            | ArrayDerivedContract
            | ArrayGather
            | ArrayScatter
            | ArrayWindow
            | ArrayWindowMap
            | ArrayConvolve => {
                return Err(invariant(
                    span,
                    "checked array operation requires operand evidence",
                ));
            }
            RecMerge | RecDrop | RecPath | RecThen | RecGet | RecSet | RecOver | RecPreview
            | RecOverSome => {
                return Err(invariant(
                    span,
                    "record operation requires checked operands",
                ))
            }
            StructuralRows => match a() {
                value @ V::Table(_) => return Ok(value),
                _ => return Err(invariant(span, "checked structural view expects a table")),
            },
            InnerJoin | LeftJoin | SemiJoin | AntiJoin | RightJoin | FullJoin | CrossJoin
            | AsofJoin | TableUnion | TableDistinct | TableSelect | DropNa | Fill | PresentOnly => {
                return Err(invariant(
                    span,
                    "checked relation requires operand evidence",
                ));
            }
            OptOrElse | OptFilter | OptFold | OptJoin | OptZip | OptGuard => {
                return Err(invariant(
                    span,
                    "checked optional operation requires operand evidence",
                ));
            }
            Present
            | SequencePure
            | OptMap
            | OptBind
            | OptResult
            | ResMap
            | ResMapErr
            | ResCollect
            | ResPartition
            | ResOk
            | ResOptional
            | ResBind
            | ResultSuccess
            | ResultFailure
            | ReadLine
            | FsList
            | OptAp
            | OptCollect
            | OptTraverse
            | ResAp
            | ResTraverse
            | ResBimap
            | SeqAp
            | ResJoin
            | SeqJoin
            | ActionJoin
            | OptLift2
            | ResLift2
            | SeqLift2
            | ActionLift2
            | SeqBind
            | SeqCollect
            | SeqTraverse
            | ActionPure
            | ActionMap
            | ActionAp
            | ActionBind
            | ActionCollect
            | ActionTraverse
            | ActionMapResult
            | ActionBindResult
            | ActionTraverseResult
            | ActionApResult
            | ActionCollectResult
            | ActionMapOptional
            | ActionBindOptional
            | ActionApOptional
            | ActionTraverseOptional
            | ActionCollectOptional
            | ActResPure
            | ActResMap
            | ActResApply
            | ActResBind
            | ActResTraverse
            | ActResCollect
            | ActResWrap
            | ActResUnwrap
            | ActResLift
            | ActResFromInner
            | ActResRecover
            | ActOptPure
            | ActOptMap
            | ActOptApply
            | ActOptBind
            | ActOptTraverse
            | ActOptCollect
            | ActOptWrap
            | ActOptUnwrap
            | ActOptLift
            | ActOptFromInner
            | ActOptRecover
            | FsMkdir
            | FsBase
            | FsJoin
            | SysArgs
            | SysEnv
            | SysPid
            | ClockNow
            | ClockMonotonic
            | StrUpper
            | StrLower
            | StrTrim
            | StrSplit
            | StrJoin
            | StrGraphemes
            | StrGraphemeCount
            | StrNfc
            | StrNfd
            | StrNfkc
            | StrNfkd
            | RxFind
            | DtDays
            | DtDate
            | JsonEncode
            | JsonDecode => {
                return Err(invariant(
                    span,
                    "checked standard library operation has no implementation",
                ));
            }
            Count => {
                let count = match a() {
                    V::Sequence(v) => v.len(),
                    V::Table(v) => v.len(),
                    V::Dict(v) => v.len(),
                    V::String(v) => {
                        self.charge_work(resources::byte_work(v.len()), span)?;
                        v.chars().count()
                    }
                    _ => {
                        return Err(error(
                            span,
                            "count expects a sequence or string in this backend",
                        ))
                    }
                };
                Ok(V::Exact(Exact::integer(count as i128, Domain::Natural)))
            }
            Range => {
                let d =
                    domain(ty).ok_or_else(|| error(span, "range has no checked numeric domain"))?;
                range_with_fuel(&a(), &a(), d, Some(&self.fuel))
            }
            Sum | Product => {
                let xs = a();
                let xs = as_seq(&xs).map_err(fail)?;
                numeric_reduce(op, xs.iter().cloned(), ty)
            }
            Apply => return self.apply_one(a(), a(), span),
            ApplyTuple => {
                let mut f = a();
                let xs = a();
                let V::Tuple(xs) = xs else {
                    return Err(error(span, "@@ expects a tuple bundle"));
                };
                for operand in xs.iter() {
                    f = self.apply_one(f, operand.clone(), span)?;
                }
                return Ok(f);
            }
            Map => {
                let (f, v) = (a(), a());
                if let V::Dict(entries) = v {
                    return resources::SharedValues::try_collect(
                        entries.len(),
                        span,
                        entries.iter().map(|(k, v)| {
                            Ok((k.clone(), self.apply_one(f.clone(), v.clone(), span)?))
                        }),
                    )
                    .map(V::Dict);
                }
                let xs = collection(v, span)?;
                return resources::SharedValues::try_collect(
                    xs.len(),
                    span,
                    xs.iter_tracked(span)
                        .map(|value| self.apply_one(f.clone(), value?, span)),
                )
                .map(V::Sequence);
            }
            ComprehensionDictionary => return self.comprehension_dictionary(a(), a(), a(), span),
            TableRows | TableFrom => {
                let v = a();
                let schema = layout(schema, span)?;
                if let V::Sequence(rows) = v {
                    rows.track().map_err(|why| error(span, why))?;
                    return Ok(Table::from_checked_rows(rows, schema));
                }
                if op == TableRows {
                    return Err(error(span, "table rows require a sequence"));
                }
                if let Some(table) = Table::from_column_record(&v, schema.clone(), span) {
                    return table;
                }
                return Table::try_from_rows(column_rows(&v, span)?, schema, span);
            }
            Rows | ComprehensionRows => match a() {
                V::Sequence(rows) if op == ComprehensionRows => Ok(V::Sequence(rows)),
                V::Table(table) => Ok(V::Sequence(table.materialize_rows(span)?)),
                _ => Err(":# expects a table"),
            },
            Filter => {
                let (predicate, v) = (a(), a());
                let xs = collection(v, span)?;
                let mut out = resources::TrackedVec::new();
                if let V::Sequence(mask) = predicate {
                    if mask.len() != xs.len() {
                        return Err(error(span, "mask length differs from collection length"));
                    }
                    if let Collection::Table(table) = &xs {
                        if table.columnar() {
                            let mut selected =
                                resources::TrackedVec::try_with_capacity(table.len())
                                    .map_err(|why| error(span, why))?;
                            for (index, value) in mask.iter().enumerate() {
                                if as_bool(value).map_err(fail)? {
                                    selected.try_push(index).map_err(|why| error(span, why))?;
                                }
                            }
                            return table.gather_tracked(selected, span);
                        }
                    }
                    for (i, b) in mask.iter().enumerate() {
                        if as_bool(b).map_err(fail)? {
                            let x = xs.get_tracked(i, span)?.ok_or_else(|| {
                                invariant(span, "checked collection index is absent")
                            })?;
                            out.try_push(x).map_err(fail)?;
                        }
                    }
                } else {
                    for x in xs.iter_tracked(span) {
                        let x = x?;
                        if as_bool(&self.apply_one(predicate.clone(), x.clone(), span)?)
                            .map_err(fail)?
                        {
                            out.try_push(x).map_err(fail)?;
                        }
                    }
                }
                Ok(wrap_shared(
                    resources::SharedValues::from_tracked(out),
                    xs.schema().cloned(),
                ))
            }
            DistinctBy => {
                let key = a();
                let rows = collection(a(), span)?;
                return super::super::relational::grouping::distinct_by(self, key, rows, span);
            }
            Group | Aggregate | GroupedReduce => {
                let key = a();
                let summarizer = if op != Group { Some(a()) } else { None };
                let rows = collection(a(), span)?;
                return super::super::relational::grouping::apply(
                    self,
                    key,
                    summarizer,
                    rows,
                    schema,
                    span,
                    op == GroupedReduce,
                );
            }
            Extend => {
                let (new, source) = (a(), a());
                let schema = layout(schema, span)?;
                let rows = collection(source, span)?;
                let (Some(TableSchema::Named(source_fields)), TableSchema::Named(output_fields)) =
                    (rows.schema().map(Rc::as_ref), schema.as_ref())
                else {
                    return Err(invariant(
                        span,
                        "df.extend needs checked named table layouts",
                    ));
                };
                let schema = if source_fields
                    .iter()
                    .zip(output_fields)
                    .all(|(a, b)| a.0 == b.0)
                {
                    schema
                } else {
                    // Column type evidence remains the checked output layout.
                    // Existing labels follow the checked source table's order.
                    let position = source_fields
                        .iter()
                        .enumerate()
                        .map(|(i, (name, _))| (name, i))
                        .collect::<HashMap<_, _>>();
                    let mut fields = output_fields.clone();
                    fields
                        .sort_by_key(|(name, _)| position.get(name).copied().unwrap_or(usize::MAX));
                    Rc::new(TableSchema::Named(fields))
                };
                let extra = column_rows(&new, span)?;
                if extra.len() != rows.len() {
                    return Err(error(
                        span,
                        "extension column length does not match table height",
                    ));
                }
                let out = resources::SharedValues::try_collect(
                    rows.len(),
                    span,
                    rows.iter_tracked(span).zip(extra.iter()).map(|(row, new)| {
                        let row = row?;
                        let old = named(&row, span)?;
                        let new = named(new, span)?;
                        for (k, _) in new.iter() {
                            if old.iter().any(|(field, _)| field == k) {
                                return Err(error(
                                    span,
                                    format!("df.extend cannot duplicate existing field {k}"),
                                ));
                            }
                        }
                        let fields = old.iter().chain(new.iter());
                        let n = old.len().checked_add(new.len()).ok_or_else(|| {
                            error(span, "record allocation exceeds addressable size")
                        })?;
                        Ok(V::Record(crate::hir_eval::value::Record::pack_at(
                            n,
                            fields.clone().map(|(k, _)| k),
                            span,
                            fields.map(|(_, v)| Ok(v.clone())),
                        )?))
                    }),
                )?;
                return Table::try_from_rows(out, schema, span);
            }
            SortAsc | SortDesc => {
                let (f, source) = (a(), a());
                let values = collection(source, span)?;
                if let Collection::Table(table) = &values {
                    if let Some(result) =
                        super::projected_sort::try_table(self, &f, table, op == SortDesc, span)
                    {
                        return result;
                    }
                }
                let mut pairs =
                    resources::TrackedVec::try_with_capacity(values.len()).map_err(fail)?;
                for v in values.iter_tracked(span) {
                    let v = v?;
                    let key = self.apply_one(f.clone(), v.clone(), span)?;
                    pairs.try_push((key, v)).map_err(fail)?;
                }
                let permutation =
                    ordering::permutation(&pairs, |pair| &pair.0, op == SortDesc, self, span)?;
                return Ok(wrap_shared(
                    resources::SharedValues::try_collect(
                        pairs.len(),
                        span,
                        permutation.iter().map(|&index| Ok(pairs[index].1.clone())),
                    )?,
                    values.schema().cloned(),
                ));
            }
            Mean | Median | StdDev => return stats(op, a(), span),
            ArrowFold | ArrowFoldUntil => {
                return Err(invariant(
                    span,
                    "Arrow stream fold requires checked operand evidence",
                ))
            }
            ArrowRead | ParquetRead => {
                let V::String(path) = a() else {
                    return Err(invariant(span, "binary read expects a checked path"));
                };
                let layout = self
                    .p
                    .instance_schema(ty)
                    .or_else(|| schema.cloned())
                    .ok_or_else(|| invariant(span, "binary read missing checked schema"))?;
                let format = if op == ArrowRead {
                    data_exchange::Format::Arrow
                } else {
                    data_exchange::Format::Parquet
                };
                return Ok(V::Action(Rc::new(Action::DataRead(format, path, layout))));
            }
            ArrowWrite | ParquetWrite => {
                let (V::String(path), V::Table(table)) = (a(), a()) else {
                    return Err(invariant(
                        span,
                        "binary write expects a checked path and table",
                    ));
                };
                let format = if op == ArrowWrite {
                    data_exchange::Format::Arrow
                } else {
                    data_exchange::Format::Parquet
                };
                return Ok(V::Action(Rc::new(Action::DataWrite(format, path, table))));
            }
            CsvRead => {
                let V::String(path) = a() else {
                    return Err(error(span, "csv.read requires a string path"));
                };
                Ok(V::Action(Rc::new(Action::CsvRead(path, schema.cloned()))))
            }
            CsvDecode => {
                let (V::String(data), Some(schema)) = (a(), schema) else {
                    return Err(invariant(
                        span,
                        "CSV decode needs checked text and table schema",
                    ));
                };
                return effects::csv_decode(self.p, &data, schema, span);
            }
            CsvEncode => return effects::csv_encode(self.p, &a(), span),
            RenderScalar => return crate::hir_eval::value::display::render_text(a(), span),
            RenderFormat => {
                let value = a();
                let V::String(options) = a() else {
                    return Err(invariant(span, "checked text format lacks literal options"));
                };
                return crate::hir_eval::value::display::format_text(value, &options, span);
            }
            CsvWrite => {
                let (path, t) = (a(), a());
                let V::String(path) = path else {
                    return Err(error(span, "csv.write requires a string path"));
                };
                Ok(V::Action(Rc::new(Action::CsvWrite(path, t))))
            }
            ComposedWrap | ComposedUnwrap => {
                return Err(invariant(span, "unresolved composed action conversion"));
            }
            Execute => {
                return Err(invariant(span, "action force bypassed native dispatch"));
            }
            Absent => Ok(V::Optional(None)),
            Has => {
                if let V::Optional(x) = a() {
                    Ok(V::Bool(x.is_some()))
                } else {
                    Err("presence test requires an optional")
                }
            }
            Unwrap => match a() {
                V::Optional(Some(v)) => Ok(v.as_ref().clone()),
                V::Optional(None) => Err("cannot unwrap ?0"),
                _ => Err("unwrap requires an optional"),
            },
            Default => match (a(), a()) {
                (_, V::Optional(Some(v))) => Ok(v.as_ref().clone()),
                (fallback, V::Optional(None)) => Ok(fallback),
                _ => Err("fallback requires an optional"),
            },
            Quantize => {
                let scale = exact_index(&a()).map_err(fail)?;
                decimal::quantize(&a(), scale)
            }
            CxMake | CxRe | CxIm | CxConj | CxAbs | CxArg | CxSqrt | CxRoot | CxPolar | CxExp
            | CxLn => crate::hir_eval::numeric::complex::apply(op, args.as_slice()),
            MathFloor | MathCeil | MathTrunc | MathRound | MathSign | MathFrac | MathRecip
            | MathExp | MathExpm1 | MathLn | MathLog10 | MathLog1p | MathSin | MathCos
            | MathTan | MathAsin | MathAcos | MathAtan | MathSinh | MathCosh | MathTanh
            | MathAsinh | MathAcosh | MathAtanh | MathRad | MathDeg | MathLog | MathPow
            | MathHypot | MathAtan2 | MathRoot | MathPi | MathE | MathTau | MathGcd | MathLcm
            | MathFact | MathChoose | MathPerm | MathModPow | MathIsqrt | MathPrime
            | MathFactor | MathDivisors | MathFib | MathGamma | MathLgamma | MathErf | MathErfc
            | MathBeta | PolyEval | PolyAdd | PolySub | PolyMul | PolyDeriv | PolyInteg
            | PolyDegree | NumBisect | NumNewton | NumIntegrate | NumInterp | NumDiff
            | CheckedSqrt | CheckedLn | CheckedLog | CheckedExp => {
                return math::apply(op, args.as_slice(), ty, mode, self, span)
            }
            ToComplex => lift_one(a(), mode, &crate::hir_eval::numeric::complex::promote),
            ToNatural | ToInteger | ToRational | ToDecimal | ToReal => lift_one(a(), mode, &|v| {
                if op == ToReal {
                    return finite(real_of(&v)?);
                }
                let v = to_exact(&v)?;
                let d = match op {
                    ToNatural => Domain::Natural,
                    ToInteger => Domain::Integer,
                    ToDecimal => Domain::Decimal,
                    _ => Domain::Rational,
                };
                if d == Domain::Decimal {
                    return decimal::decimal_from_exact(&v);
                }
                if let V::Exact(n) = v {
                    return Ok(V::Exact(n.as_domain(d)?));
                }
                wide::ratio_value(wide::ratio(&v)?, d)
            }),
        };
        result.map_err(fail)
    }
}

fn core_scalar_unary(op: CoreOp, a: V, ty: &Type, mode: Option<LiftMode>) -> NumericResult<V> {
    use CoreOp::*;
    lift_one(a, mode, &|v| {
        if op == Sqrt {
            return crate::hir_eval::arithmetic::sqrt(&v);
        }
        if op == Not {
            return Ok(V::Bool(!as_bool(&v)?));
        }
        if *inner_type(ty) == Type::Prim(Prim::R) {
            let V::Real(n) = v else {
                return Err("expected finite real operand");
            };
            return finite(if op == Abs { n.abs() } else { -n });
        }
        let k = domain(inner_type(ty)).ok_or("numeric domain is unresolved at typed execution")?;
        exact_unary(op, &v, k)
    })
}
