//! Strict partition, order and value callbacks for row-aligned table windows.
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::WindowColumnSite,
    hir_eval::{
        engine::{call_args::CallArgs, type_heap_bytes},
        relational::window::{self, WindowRows},
        resources, Table,
    },
};

type Selector = (V, Type);

enum Stage {
    Partition,
    Order(usize),
    Value { partition: usize, order: V },
}

struct State {
    op: CoreOp,
    table: Rc<Table>,
    rows: WindowRows,
    partition: Selector,
    order: Selector,
    value: Option<Selector>,
    count: Option<(V, usize)>,
    output: Type,
    stage: Stage,
    current_row: V,
    span: Span,
}

impl State {
    fn request(&self, selector: &Selector, eval: &Eval<'_>) -> R<NativeRequest> {
        NativeRequest::checked(
            &selector.0,
            &selector.1,
            self.current_row.clone(),
            self.span,
            eval.backend,
        )
    }

    fn accept(&mut self, value: V, eval: &Eval<'_>) -> R<Option<NativeRequest>> {
        match std::mem::replace(&mut self.stage, Stage::Partition) {
            Stage::Partition => {
                let partition = self.rows.partition(&value)?;
                self.stage = Stage::Order(partition);
                return self.request(&self.order, eval).map(Some);
            }
            Stage::Order(partition) => {
                self.rows.admit_order(&value)?;
                if let Some(selector) = &self.value {
                    self.stage = Stage::Value {
                        partition,
                        order: value,
                    };
                    return self.request(selector, eval).map(Some);
                }
                self.rows.push(partition, value, V::Unit);
            }
            Stage::Value { partition, order } => self.rows.push(partition, order, value),
        }
        self.current_row = V::Unit;
        if self.rows.len() == self.table.len() {
            return Ok(None);
        }
        self.current_row = row_at(&self.table, self.rows.len(), self.span)?;
        self.request(&self.partition, eval).map(Some)
    }

    fn finish(self, eval: &mut Eval<'_>) -> R<V> {
        let order = selector_result(&self.order.1, self.span)?;
        let item = self
            .value
            .as_ref()
            .map(|value| selector_result(&value.1, self.span))
            .transpose()?;
        let count = self.count.as_ref().map(|(value, count)| (value, *count));
        self.rows
            .finish(self.op, count, order, item, &self.output, eval)
    }

    fn retained_bytes(&self) -> R<usize> {
        [&self.partition.1, &self.order.1, &self.output]
            .into_iter()
            .chain(self.value.iter().map(|selector| &selector.1))
            .try_fold(size_of::<State>(), |total, ty| {
                let bytes = type_heap_bytes(ty).map_err(|why| error(self.span, why))?;
                total
                    .checked_add(bytes)
                    .ok_or_else(|| error(self.span, resources::TRACKED_MEMORY_LIMIT))
            })
    }
}

fn selector_result(signature: &Type, span: Span) -> R<&Type> {
    match signature {
        Type::Fun(_, result) => Ok(result),
        _ => Err(invariant(span, "window callback lost its checked result")),
    }
}

fn row_at(table: &Table, row: usize, span: Span) -> R<V> {
    table
        .get_tracked(row, span)?
        .ok_or_else(|| invariant(span, "checked window row is absent"))
}

pub(super) struct WindowColumnPending {
    state: Box<State>,
    _memory: resources::MemoryReservation,
}

impl WindowColumnPending {
    fn start(state: State, eval: &Eval<'_>) -> R<NativeStep> {
        let request = state.request(&state.partition, eval)?;
        let memory =
            resources::reserve(state.retained_bytes()?).map_err(|why| error(state.span, why))?;
        Ok(NativeStep::Call(
            request,
            NativePending::WindowColumn(Self {
                state: Box::new(state),
                _memory: memory,
            }),
        ))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        Ok(if let Some(request) = self.state.accept(value, eval)? {
            NativeStep::Call(request, NativePending::WindowColumn(self))
        } else {
            NativeStep::Done(self.state.finish(eval)?)
        })
    }
}

impl Machine<'_> {
    pub(super) fn window_column_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: WindowColumnSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified table window origin"))?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::WindowColumn(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified table window destination"))?;
        eval.tick(span)?;
        eval.record(Event::VmOwnedWindowColumn);
        let source = args.len() - 1;
        let table_type = eval.type_at(&eval.p.node(call.operands()[source]).ty, self.active.env);
        window::table(&args[source], &table_type, span)?;
        let V::Table(table) = &args[source] else {
            return Err(invariant(span, "verified window lost its checked table"));
        };
        let count = window::window_count(site.operation, site.has_count().then(|| &args[0]), span)?;
        let step = if table.len() == 0 {
            NativeStep::Done(V::Sequence([].into()))
        } else {
            let rows = WindowRows::new(table.len(), span)?;
            let base = usize::from(site.has_count());
            let selector = |index: usize| {
                let operand = call.operands()[index];
                (
                    args[index].clone(),
                    eval.type_at(&eval.p.node(operand).ty, self.active.env),
                )
            };
            let state = State {
                op: site.operation,
                table: table.clone(),
                rows,
                partition: selector(base),
                order: selector(base + 1),
                value: (source == base + 3).then(|| selector(base + 2)),
                count: count.map(|(value, count)| (value.clone(), count)),
                output: eval.type_at(call.result(), self.active.env),
                stage: Stage::Partition,
                current_row: row_at(table, 0, span)?,
                span,
            };
            WindowColumnPending::start(state, eval)?
        };
        self.advance_native(
            eval,
            destination,
            NativeFamily::WindowColumn,
            step,
            None,
            span,
        )
    }
}
