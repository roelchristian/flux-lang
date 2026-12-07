//! Adapt a source-owned whole-table query to the shared native demand
//! protocol. A suspended barrier cannot re-enter the HIR evaluator.
use super::super::call_args::CallArgs;
use super::filter_demand::{start_filter, FilterPending, FilterStep};
use super::group_demand::{GroupPending, GroupStep, Summarizer, SummaryMode};
use super::join_demand::key_request;
use super::native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep};
use super::sort_demand::{start_sort, SortPending, SortStep};
use super::*;
use crate::hir_eval::{relational::query::demand::RowResume, resources, value::collection};
use crate::{
    hir::{
        executable::{query_window_signature, EmptyQueryPlan, EmptyQueryReturn, QuerySite},
        CoreOp,
    },
    hir_eval::{
        joins::{JoinCursor, JoinStep},
        relational::query::{
            demand::{Cursor, GraphAdmission, RowOperation, Step, Ticket},
            Query,
        },
    },
};

/// Keep row-stage custody outside the historical query return layout.
struct RowStorage {
    resume: RowResume,
    _memory: resources::MemoryReservation,
}

pub(super) mod profile;
use super::table_select_demand::{ProjectPending, ProjectStep};
use profile::Profile;

enum RowPending {
    Sort(SortPending),
    Filter(FilterPending),
    Project(ProjectPending),
    Join(Box<JoinCursor>, resources::MemoryReservation),
    Aggregate(GroupPending),
}

enum RowStep {
    Done(V),
    Call(NativeRequest, RowPending),
}

impl From<SortStep> for RowStep {
    fn from(step: SortStep) -> Self {
        match step {
            SortStep::Done(value) => Self::Done(value),
            SortStep::Call(request, pending) => Self::Call(request, RowPending::Sort(pending)),
        }
    }
}

impl From<FilterStep> for RowStep {
    fn from(step: FilterStep) -> Self {
        match step {
            FilterStep::Done(value) => Self::Done(value),
            FilterStep::Call(request, pending) => Self::Call(request, RowPending::Filter(pending)),
        }
    }
}

impl From<ProjectStep> for RowStep {
    fn from(step: ProjectStep) -> Self {
        match step {
            ProjectStep::Done(value) => Self::Done(value),
            ProjectStep::Call(request, pending) => {
                Self::Call(request, RowPending::Project(pending))
            }
        }
    }
}

impl From<GroupStep> for RowStep {
    fn from(step: GroupStep) -> Self {
        match step {
            GroupStep::Done(value) => Self::Done(value),
            GroupStep::Call(request, pending) => {
                Self::Call(request, RowPending::Aggregate(pending))
            }
        }
    }
}

pub(super) struct QueryRowPending {
    row: RowPending,
    storage: Box<RowStorage>,
}

struct CurriedSummary<'a> {
    factory: ExprId,
    closure: ExprId,
    signature: &'a Type,
    span: Span,
}

impl QueryRowPending {
    fn curried_summary(&self, program: &HirProgram) -> R<Option<CurriedSummary<'_>>> {
        let RowPending::Aggregate(aggregate) = &self.row else {
            return Ok(None);
        };
        let Some((signature, span)) = aggregate.curried_summary_signature() else {
            return Ok(None);
        };
        let (factory, closure) = self
            .storage
            .resume
            .curried_summary_bodies(program)
            .ok_or_else(|| invariant(span, "aggregate lost its verified summary closure"))?;
        Ok(Some(CurriedSummary {
            factory,
            closure,
            signature,
            span,
        }))
    }

    pub(super) fn curried_summary_factory(&self, program: &HirProgram) -> R<Option<ExprId>> {
        Ok(self
            .curried_summary(program)?
            .map(|summary| summary.factory))
    }

    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        use crate::hir::executable::signature_instance_in;
        use crate::hir_eval::relational::query::checked_user_predicate;

        let value = if let Some(summary) = self.curried_summary(eval.p)? {
            let invalid =
                || invariant(summary.span, "aggregate returned a foreign summary closure");
            let V::Fun(fun) = &value else {
                return Err(invalid());
            };
            let Function::User { descriptor, .. } = &fun.code else {
                return Err(invalid());
            };
            if descriptor.body != summary.closure
                || fun.bound.is_some()
                || !checked_user_predicate(eval.p, fun, summary.signature)
                || !fun.instance.as_ref().is_some_and(|instance| {
                    signature_instance_in(Some(eval.p), summary.signature, instance)
                })
            {
                return Err(invalid());
            }
            Eval::specialize_result(value, summary.signature.clone())
        } else {
            value
        };
        let next = match self.row {
            RowPending::Sort(sort) => RowStep::from(sort.accept(eval, value)?),
            RowPending::Filter(filter) => RowStep::from(filter.accept(eval, value)?),
            RowPending::Project(project) => RowStep::from(project.accept(eval, value)?),
            RowPending::Aggregate(aggregate) => RowStep::from(aggregate.accept(eval, value)?),
            RowPending::Join(mut join, memory) => {
                join.accept(eval, value)?;
                match join.step(eval)? {
                    JoinStep::Done(value) => RowStep::Done(value),
                    JoinStep::Call(request) => RowStep::Call(
                        key_request(request, eval.backend)?,
                        RowPending::Join(join, memory),
                    ),
                }
            }
        };
        match next {
            RowStep::Call(request, row) => Ok(NativeStep::Call(
                request,
                NativePending::QueryRows(Self {
                    row,
                    storage: self.storage,
                }),
            )),
            RowStep::Done(value) => {
                let RowStorage { resume, _memory } = *self.storage;
                drop(_memory);
                query_step(resume.accept(eval, value)?, eval)
            }
        }
    }
}

impl Machine<'_> {
    #[inline(never)]
    pub(super) fn query_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: QuerySite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified query call origin"))?;
        eval.record(Event::NucleusRelationalCall);
        eval.record(Event::DirectValueBuffer);
        match site.operation {
            CoreOp::QueryReshape | CoreOp::QueryWindow => {
                let ([f, V::Query(_)], [callback, _]) = (&*args, call.operands()) else {
                    return Err(invariant(
                        span,
                        "verified query barrier needs a callback and plan",
                    ));
                };
                let checked = self.native_callback(f, &eval.p.node(*callback).ty, span)?;
                if Some(checked) != site.callback {
                    return Err(invariant(
                        span,
                        "verified query barrier has a foreign callback",
                    ));
                }
                let value =
                    eval.invoke_kernel_call(site.origin, &call, self.active.env, args.into_vec())?;
                return self.put(dest, value, span);
            }
            CoreOp::QueryLimit | CoreOp::QueryDistinct if self.image.code.query_window_lane() => {
                // These exact positional Limit or named Distinct constructors
                // retain their input plan without demanding it.
                let value =
                    eval.invoke_kernel_call(site.origin, &call, self.active.env, args.into_vec())?;
                return self.put(dest, value, span);
            }
            CoreOp::QueryMaterialize | CoreOp::QueryProfile => {}
            _ => return Err(invariant(span, "invalid verified query operation")),
        }
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Query(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified query return owner"))?;
        let CallArgs::Unary([V::Query(plan)]) = args else {
            return Err(invariant(span, "verified query terminal lost its plan"));
        };
        if site.generic || site.empty_plan.is_some() {
            let row = if site.operation == CoreOp::QueryProfile {
                let [input] = call.operands() else {
                    return Err(invariant(span, "generic query profile lost its operand"));
                };
                eval.type_at(&eval.p.node(*input).ty, self.active.env)
                    .query_row()
                    .cloned()
            } else if let Type::Table(row) = eval.type_at(call.result(), self.active.env) {
                Some(*row)
            } else {
                None
            }
            .ok_or_else(|| invariant(span, "generic query terminal lost its row witness"))?;
            let step = if let Some(proof) = site.empty_plan {
                let invalid = || invariant(span, "verified symbolic query lost its source plan");
                if site.callback.is_some()
                    || site.distinct_terminal
                    || !self.image.code.generic_calls()
                {
                    return Err(invalid());
                }
                self.prepare_symbolic_query(eval, site.operation, plan, &row, proof, span)?
            } else {
                self.prepare_generic_query(eval, site.operation, plan, &row, span)?
            };
            return self.advance_native(eval, destination, NativeFamily::Query, step, None, span);
        }
        let window = self.image.code.query_window_lane()
            && matches!(call.result(), Type::Table(row) if matches!(row.as_ref(), Type::Tuple(_)));
        let mut expected = site.callback;
        let ticket = if site.distinct_terminal {
            let Type::Table(row) = call.result() else {
                return Err(invariant(
                    span,
                    "verified Distinct terminal lost its row type",
                ));
            };
            Ticket::prepare_distinct(&plan, row)
        } else {
            Ticket::prepare(
            &plan,
            Some(&mut |f, ty, span| {
                let reshape =
                    matches!(ty, Type::Fun(_, output) if matches!(output.as_ref(), Type::Table(_)));
                let positional = window && query_window_signature(ty);
                if site.callback.is_some() {
                    // A returned plan has exactly one required callback. Its
                    // kind and owner are checked again at every demand.
                    return (if window { positional } else { reshape })
                        && self
                            .native_callback(f, ty, span)
                            .is_ok_and(|actual| expected.take() == Some(actual));
                }
                (reshape || positional) && self.native_callback(f, ty, span).is_ok()
            }),
        )
            .filter(|_| expected.is_none())
        }
        .ok_or_else(|| invariant(span, "verified query materialization lost its closed plan"))?;
        let step = open_query_terminal(eval, site.operation, plan, ticket, span)?;
        self.advance_native(eval, destination, NativeFamily::Query, step, None, span)
    }

    pub(super) fn prepare_generic_query(
        &self,
        eval: &mut Eval<'_>,
        operation: CoreOp,
        plan: Rc<Query>,
        row: &Type,
        span: Span,
    ) -> R<NativeStep> {
        if !self.image.code.generic_calls() {
            return Err(invariant(
                span,
                "generic query demand has no complete callable image",
            ));
        }
        let mut check = |callback: &V, signature: &Type, at| {
            self.checked_native_callable(eval, callback, signature, at)
                .is_ok()
        };
        let ticket = if Ticket::requires_graph(&plan) {
            match Ticket::prepare_graph(&plan, row, eval.p, &mut check)? {
                GraphAdmission::Owned(ticket) => Some(ticket),
                GraphAdmission::Invalid => None,
            }
        } else {
            Ticket::prepare_generic(&plan, row, eval.p, &mut check)
        }
        .ok_or_else(|| invariant(span, "verified query materialization lost its closed plan"))?;
        open_query_terminal(eval, operation, plan, ticket, span)
    }

    pub(super) fn prepare_symbolic_query(
        &self,
        eval: &mut Eval<'_>,
        operation: CoreOp,
        plan: Rc<Query>,
        row: &Type,
        proof: EmptyQueryPlan,
        span: Span,
    ) -> R<NativeStep> {
        let mut check = |callback: &V, signature: &Type, at| {
            self.checked_native_callable(eval, callback, signature, at)
                .is_ok()
        };
        let ticket = Ticket::prepare_verified_symbolic(
            &plan,
            row,
            proof,
            eval.p,
            &self.image.code,
            Some(&mut check),
        )?
        .ok_or_else(|| invariant(span, "verified symbolic query lost its source plan"))?;
        run_query_terminal(eval, operation, plan, span, |compact| {
            if compact {
                ticket.open_compact_owned(span)
            } else {
                ticket.open(span)
            }
        })
    }
}

pub(super) fn check_symbolic_query_return(
    program: &HirProgram,
    image: &ExecutableModule,
    value: &V,
    proof: EmptyQueryReturn,
    span: Span,
) -> R<()> {
    use crate::hir::executable::signature_instance_in;

    let (body, ticket) = match proof {
        EmptyQueryReturn::Plan { body, plan } => (body, plan),
        EmptyQueryReturn::Table { body, kind } => {
            return super::empty_extension::matches_observed(
                program,
                kind,
                &program.node(body).ty,
                value,
            )
            .then_some(())
            .ok_or_else(|| invariant(span, "query return lost its materialized table layout"));
        }
    };
    let invalid = || invariant(span, "symbolic query return lost its checked source plan");
    let V::Query(plan) = value else {
        return Err(invalid());
    };
    let authored = program
        .arena
        .get(body.0)
        .and_then(|body| body.ty.query_row())
        .ok_or_else(invalid)?;
    let row = plan.row_type();
    if !signature_instance_in(Some(program), authored, row)
        || Ticket::prepare_verified_symbolic(plan, row, ticket, program, image, None)?.is_none()
    {
        return Err(invalid());
    }
    Ok(())
}

fn open_query_terminal(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    plan: Rc<Query>,
    ticket: Ticket,
    span: Span,
) -> R<NativeStep> {
    run_query_terminal(eval, operation, plan, span, |compact| {
        if compact {
            ticket.open_compact_owned(span)
        } else {
            ticket.open(span)
        }
    })
}

fn run_query_terminal(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    plan: Rc<Query>,
    span: Span,
    open: impl FnOnce(bool) -> R<Cursor>,
) -> R<NativeStep> {
    // Same terminal admission before stack reservation and first source.
    eval.tick(span)?;
    eval.record(Event::VmOwnedQueryMaterialize);
    let profile = (operation == CoreOp::QueryProfile)
        .then(|| Profile::new(plan, eval.fuel.remaining(), span));
    let cursor = open(eval.backend == ExecutionBackend::Vm)?;
    let step = query_step(cursor.step(eval)?, eval)?;
    match profile {
        Some(profile) => profile.start(step, eval),
        None => Ok(step),
    }
}

pub(super) fn query_step(mut step: Step, eval: &mut Eval<'_>) -> R<NativeStep> {
    loop {
        match step {
            Step::Done(value) => return Ok(NativeStep::Done(value)),
            Step::Call(demand, pending) => {
                let request = NativeRequest::checked(
                    demand.callback(),
                    demand.signature(),
                    demand.argument.clone(),
                    demand.span(),
                    eval.backend,
                )?;
                return Ok(NativeStep::Call(request, NativePending::Query(pending)));
            }
            Step::Join(stage) => {
                let (mut join, resume, span) = stage.into_parts();
                match join.step(eval)? {
                    JoinStep::Done(value) => step = resume.accept(eval, value)?,
                    JoinStep::Call(request) => {
                        let bytes = join.retained_bytes().map_err(|why| error(span, why))?;
                        let join_memory =
                            resources::reserve(bytes).map_err(|why| error(span, why))?;
                        let memory = resources::reserve_for::<RowStorage>(1)
                            .map_err(|why| error(span, why))?;
                        return Ok(NativeStep::Call(
                            key_request(request, eval.backend)?,
                            NativePending::QueryRows(QueryRowPending {
                                row: RowPending::Join(Box::new(join), join_memory),
                                storage: Box::new(RowStorage {
                                    resume,
                                    _memory: memory,
                                }),
                            }),
                        ));
                    }
                }
            }
            Step::Rows(stage) => {
                let (callback, signature, source, operation, span, resume) = stage.into_parts();
                let row = match operation {
                    RowOperation::Sort { descending } => RowStep::from(start_sort(
                        eval, callback, signature, source, descending, span,
                    )?),
                    RowOperation::Filter => RowStep::from(start_filter(
                        eval,
                        callback,
                        signature,
                        collection(source, span)?,
                        span,
                    )?),
                    RowOperation::Project(target) => RowStep::from(ProjectPending::start(
                        eval,
                        callback,
                        (signature, None),
                        source,
                        target,
                        span,
                    )?),
                    RowOperation::Aggregate {
                        summarize,
                        signature: summary_signature,
                        target,
                        curried_summary,
                    } => RowStep::from(GroupPending::start(
                        eval,
                        (callback, signature),
                        Some(Summarizer {
                            callback: summarize,
                            signature: summary_signature,
                            target,
                            mode: if curried_summary {
                                SummaryMode::VerifiedCurried
                            } else {
                                SummaryMode::Curried
                            },
                        }),
                        collection(source, span)?,
                        false,
                        None,
                        span,
                    )?),
                };
                match row {
                    RowStep::Done(value) => step = resume.accept(eval, value)?,
                    RowStep::Call(request, row) => {
                        let memory = resources::reserve_for::<RowStorage>(1)
                            .map_err(|why| error(span, why))?;
                        let storage = Box::new(RowStorage {
                            resume,
                            _memory: memory,
                        });
                        return Ok(NativeStep::Call(
                            request,
                            NativePending::QueryRows(QueryRowPending { row, storage }),
                        ));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod ordering_tests;
#[cfg(test)]
mod tests;
