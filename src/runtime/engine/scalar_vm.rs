//! Opt-in iterative execution of the independently verified scalar image.
//! HIR still owns lexical frame leases, the shared call ABI and host actions.
use super::{control::Control, error, execution::Evaluation, invariant, measure::Event, Eval, R};
use crate::{
    hir::{
        executable::{Binding, Callee, ExecutableModule, FunctionId, Instruction, Origin, Pc, Reg},
        Definition, ExecutionIr, ExprId, HirProgram, Span,
    },
    hir_eval::{as_bool, resources::TrackedVec, wide, V},
    resolve::SymbolId,
    types::Type,
};
use std::cell::Cell;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

/// Scoped developer-only execution opt-in used by the CLI and differential
/// tests. Nested invocations and unwinding restore the previous selection.
#[doc(hidden)]
pub fn with_registrum<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ENABLED.set(self.0);
        }
    }
    let _reset = Restore(ENABLED.replace(enabled));
    run()
}

pub(super) struct Image {
    code: ExecutableModule,
    bodies: Vec<Option<FunctionId>>,
}

pub(super) fn admit(program: &HirProgram) -> R<Option<Image>> {
    if !ENABLED.get() {
        return Ok(None);
    }
    let Some(code) =
        ExecutableModule::admit(ExecutionIr::from_prepared(program)).map_err(Control::Fatal)?
    else {
        return Ok(None);
    };
    let mut bodies = vec![None; program.arena.len()];
    for (index, function) in code.functions.iter().enumerate() {
        let body = code.code[function.start.0 as usize].source;
        bodies[body.0] = Some(FunctionId(index as u32));
    }
    Ok(Some(Image { code, bodies }))
}

impl Image {
    pub(super) fn body(&self, body: ExprId) -> Option<FunctionId> {
        self.bodies.get(body.0).copied().flatten()
    }

    fn declaration<'a>(
        &self,
        program: &'a HirProgram,
        function: FunctionId,
    ) -> Option<&'a Definition> {
        match self.code.functions[function.0 as usize].origin {
            Origin::Named { group, slot } => Some(&program.groups[group as usize][slot as usize]),
            Origin::Entry => None,
        }
    }

    fn start(
        &self,
        function: FunctionId,
        env: usize,
        base: usize,
        scopes_base: usize,
    ) -> Activation {
        Activation {
            function,
            pc: self.code.functions[function.0 as usize].start,
            env,
            base,
            scopes_base,
            fresh: true,
        }
    }
}

/// Cursor over one function's operand/register window. Arguments still live
/// in an existing checked lexical activation; only temporaries live here.
struct Activation {
    function: FunctionId,
    pc: Pc,
    env: usize,
    base: usize,
    scopes_base: usize,
    fresh: bool,
}

struct Continuation {
    caller: Activation,
    dest: Reg,
    mark: usize,
}

struct Expression {
    mark: usize,
    resolved: Option<V>,
    builtin: bool,
}

struct Machine<'a> {
    image: &'a Image,
    regs: TrackedVec<Option<V>>,
    scopes: TrackedVec<Expression>,
    continuations: TrackedVec<Continuation>,
    active: Activation,
    // An authored arm or tail callable inherits its eval-entry reclamation
    // mark but replaces its logical depth slot instead of nesting it.
    entering_mark: Option<usize>,
}

pub(super) fn run(
    eval: &mut Eval<'_>,
    image: &Image,
    function: FunctionId,
    env: usize,
    entry_mark: usize,
) -> R<V> {
    let depth = eval.depth;
    let mut vm = Machine {
        image,
        regs: TrackedVec::new(),
        scopes: TrackedVec::new(),
        continuations: TrackedVec::new(),
        active: image.start(function, env, 0, 0),
        entering_mark: Some(entry_mark),
    };
    let result = vm.execute(eval);
    // The reference stack would have unwound each with_expression scope on
    // failure. Reset only this bridge's contribution, including on cancel.
    eval.depth = depth;
    result
}

impl Machine<'_> {
    fn index(&self, reg: Reg, span: Span) -> R<usize> {
        let formals = self.image.code.functions[self.active.function.0 as usize].arity;
        let index = reg
            .0
            .checked_sub(formals)
            .ok_or_else(|| invariant(span, "formal used as a VM temporary"))?;
        Ok(self.active.base + usize::from(index))
    }

    fn take(&mut self, reg: Reg, span: Span) -> R<V> {
        let index = self.index(reg, span)?;
        self.regs
            .get_mut(index)
            .and_then(Option::take)
            .ok_or_else(|| invariant(span, "uninitialized verified scalar register"))
    }

    fn put(&mut self, reg: Reg, value: V, span: Span) -> R<()> {
        let index = self.index(reg, span)?;
        let cell = self
            .regs
            .get_mut(index)
            .ok_or_else(|| invariant(span, "invalid verified scalar destination"))?;
        *cell = Some(value);
        Ok(())
    }

    fn exit_expression(&mut self, eval: &mut Eval<'_>, span: Span) -> R<Expression> {
        let scope = self
            .scopes
            .pop()
            .ok_or_else(|| invariant(span, "missing VM expression scope"))?;
        eval.depth -= 1;
        Ok(scope)
    }

    fn end_value(&mut self, eval: &mut Eval<'_>, reg: Reg, span: Span) -> R<()> {
        let scope = self.exit_expression(eval, span)?;
        let mut value = wide::guard_value(self.take(reg, span)?).map_err(|why| error(span, why))?;
        if scope.builtin {
            value = wide::guard_embedded(value).map_err(|why| error(span, why))?;
        }
        eval.frames.truncate(scope.mark);
        self.put(reg, value, span)
    }

    fn binding(&self, program: &HirProgram, binding: Binding, span: Span) -> R<(usize, SymbolId)> {
        match binding {
            Binding::Formal(id) => self
                .image
                .declaration(program, self.active.function)
                .and_then(|decl| decl.formals.get(usize::from(id.0)))
                .map(|symbol| (self.active.env, *symbol))
                .ok_or_else(|| invariant(span, "invalid verified scalar formal")),
            Binding::Global(id) => self
                .image
                .declaration(program, self.image.code.globals[id.0 as usize])
                .map(|decl| (0, decl.symbol))
                .ok_or_else(|| invariant(span, "invalid verified scalar global")),
        }
    }

    fn execute(&mut self, eval: &mut Eval<'_>) -> R<V> {
        use super::call_args::CallArgs;
        loop {
            let instruction = &self.image.code.code[self.active.pc.0 as usize];
            self.active.pc.0 += 1;
            let span = self.image.code.span(instruction.source);
            eval.record(Event::ScalarVmInstruction);
            match instruction.op {
                Instruction::Enter => {
                    eval.enter_expression(span)?;
                    let mark = self
                        .entering_mark
                        .take()
                        .unwrap_or_else(|| eval.frames.len());
                    self.scopes
                        .try_push(Expression {
                            mark,
                            resolved: None,
                            builtin: false,
                        })
                        .map_err(|why| error(span, why))?;
                    if self.active.fresh {
                        let desc = &self.image.code.functions[self.active.function.0 as usize];
                        for _ in usize::from(desc.arity)..desc.register_count() {
                            self.regs.try_push(None).map_err(|why| error(span, why))?;
                        }
                        self.active.fresh = false;
                    }
                }
                Instruction::Constant { dest, value } => {
                    let (literal, primitive) = self.image.code.constant(value);
                    let value =
                        eval.eval_literal(literal, &Type::Prim(primitive), self.active.env, span)?;
                    self.put(dest, value, span)?;
                }
                Instruction::Read { dest, binding } => {
                    let (env, symbol) = self.binding(eval.p, binding, span)?;
                    self.put(
                        dest,
                        eval.load_at(env, instruction.source, symbol, span)?,
                        span,
                    )?;
                }
                Instruction::Resolve(id) => {
                    let Callee::Direct(function) = self.image.code.sites[id.0 as usize].callee
                    else {
                        return Err(invariant(span, "non-direct verified resolver"));
                    };
                    let decl = self
                        .image
                        .declaration(eval.p, function)
                        .ok_or_else(|| invariant(span, "missing verified callable declaration"))?;
                    let value =
                        eval.load_at(self.active.env, instruction.source, decl.symbol, span)?;
                    self.scopes
                        .last_mut()
                        .ok_or_else(|| invariant(span, "missing verified call scope"))?
                        .resolved = Some(value);
                }
                Instruction::Call { dest, site } => {
                    let call = &self.image.code.sites[site.0 as usize];
                    let args = CallArgs::try_from_exact(
                        call.operands.iter().map(|&reg| self.take(reg, span)),
                    )?;
                    let scope = self
                        .scopes
                        .last_mut()
                        .ok_or_else(|| invariant(span, "missing verified call scope"))?;
                    let mut mark = scope.mark;
                    match call.callee {
                        Callee::Scalar(op) => {
                            scope.builtin = true;
                            let result = match &call.evidence {
                                Some(crate::core::operation::Operation::Numeric {
                                    result, ..
                                }) => result.clone(),
                                _ => Type::Prim(
                                    self.image
                                        .code
                                        .register_primitive(self.active.function, dest),
                                ),
                            };
                            eval.record(Event::DirectValueBuffer);
                            let value =
                                eval.core(op, args.into_vec(), &result, None, call.lift, span)?;
                            self.put(dest, value, span)?;
                        }
                        Callee::Direct(function) => {
                            if args.len() > 2 {
                                eval.record(Event::DirectValueBuffer);
                            }
                            let callable = scope.resolved.take().ok_or_else(|| {
                                invariant(span, "missing verified resolved callable")
                            })?;
                            // The image proved exact saturated primitive input
                            // and result types. The shared closed-call ABI
                            // admits work, the inherited frame and bindings.
                            let Evaluation::Next(body, env) = eval.prepare_apply(
                                callable,
                                args,
                                None,
                                None,
                                span,
                                Some(&mut mark),
                            )?
                            else {
                                return Err(invariant(
                                    span,
                                    "verified scalar call left its execution cohort",
                                ));
                            };
                            if self.image.body(body) != Some(function) {
                                return Err(invariant(
                                    span,
                                    "verified scalar call left its execution cohort",
                                ));
                            }
                            self.exit_expression(eval, span)?;
                            self.entering_mark = Some(mark);
                            let scopes = self.scopes.len();
                            if scopes == self.active.scopes_base {
                                self.regs.truncate(self.active.base);
                                self.active =
                                    self.image.start(function, env, self.active.base, scopes);
                            } else {
                                // The call's Finish is discharged by the
                                // callee's tail eval, not replayed on return.
                                self.active.pc.0 += 1;
                                let next = self.image.start(function, env, self.regs.len(), scopes);
                                let caller = std::mem::replace(&mut self.active, next);
                                self.continuations
                                    .try_push(Continuation { caller, dest, mark })
                                    .map_err(|why| error(span, why))?;
                            }
                        }
                    }
                }
                Instruction::BranchFalse { cond, next } => {
                    if !as_bool(&self.take(cond, span)?).map_err(|why| error(span, why))? {
                        self.active.pc = next;
                    }
                }
                Instruction::TailArm => {
                    self.entering_mark = Some(self.exit_expression(eval, span)?.mark);
                }
                Instruction::Move { dest, source } => {
                    let value = self.take(source, span)?;
                    self.put(dest, value, span)?;
                }
                Instruction::Jump(pc) => self.active.pc = pc,
                Instruction::Finish(reg) => self.end_value(eval, reg, span)?,
                Instruction::Return(reg) => {
                    let value = self.take(reg, span)?;
                    let Some(resume) = self.continuations.pop() else {
                        return Ok(value);
                    };
                    eval.frames.truncate(resume.mark);
                    self.regs.truncate(self.active.base);
                    self.active = resume.caller;
                    self.put(resume.dest, value, span)?;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registrum_runs_deep_non_tail_mutual_and_tail_calls_on_a_small_native_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let source = r#"
count(a:n):n := ? =>
    = a 0n : 0n
    _ : + 1n (peer (- a 1n))
peer(a:n):n := ? =>
    = a 0n : 0n
    _ : + 1n (count (- a 1n))
loop(a:n, b:n):n := ? =>
    = a 0n : b
    _ : loop (- a 1n) (+ b 1n)
!^ =>
    ! print count 103n
    ! print loop 12000n 0n
"#;
                let program = crate::parser::parse(source).unwrap();
                let prepared =
                    crate::semantic::prepare(&program, crate::semantic::Mode::Script).unwrap();
                with_registrum(true, || {
                    let mut output = Vec::new();
                    let (_, metrics, _) = prepared
                        .run_with_host_execution_metrics(
                            &mut crate::FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            crate::RuntimeOptions::default(),
                            false,
                        )
                        .unwrap();
                    assert_eq!(output, b"103\n12000\n");
                    assert!(metrics.scalar_vm_instructions > 100_000);
                });
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
