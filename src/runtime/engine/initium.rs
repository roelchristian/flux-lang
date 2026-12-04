//! Drive an admitted root binding schedule without evaluating HIR expressions.
//! Entrypoint construction and forcing are a separate ownership boundary.
use super::{measure::Event, scalar_vm, Eval, R};
use crate::{
    hir::executable::{ExecutableStartup, StartupStep},
    hir_eval::cancellation,
};

pub(super) fn execute(
    eval: &mut Eval<'_>,
    image: &scalar_vm::Image,
    startup: &ExecutableStartup<'_, '_>,
) -> R<()> {
    eval.vm_startup_active = true;
    let result = execute_checked(eval, image, startup);
    eval.vm_startup_active = false;
    result
}

fn execute_checked(
    eval: &mut Eval<'_>,
    image: &scalar_vm::Image,
    startup: &ExecutableStartup<'_, '_>,
) -> R<()> {
    for step in startup.steps() {
        match step {
            StartupStep::Callable { slot, def, early } => {
                if early {
                    cancellation::checkpoint(def.span)?;
                }
                // The shared callable-shell constructor does not run its body.
                // Check the admitted root coordinate, not the VM globals index.
                if eval.binding_index(0, def.symbol, def.span)? != slot {
                    return Err(super::invariant(
                        def.span,
                        "checked startup callable slot changed",
                    ));
                }
                eval.define_fun(def, 0)?;
                eval.record(Event::VmStartupCallableInstall);
                #[cfg(test)]
                tests::record(tests::Transition::Callable(slot));
            }
            StartupStep::Initializer {
                slot,
                def,
                function,
            } => {
                // Reserve storage before the first expression checkpoint.
                // A prepared slot stays unreadable until a successful return.
                eval.prepare_slot(0, slot, def.span)?;
                let mark = eval.frames.len();
                eval.record(Event::VmStartupInitializerEntry);
                #[cfg(test)]
                tests::record(tests::Transition::Enter(slot, def.body, function));
                let value = scalar_vm::run(eval, image, function, 0, (mark, 0))?;
                eval.finish_frame_scope(mark, &value, |eval| {
                    eval.frame_free_at(&eval.p.node(def.body).ty, 0)
                });
                eval.record(Event::VmStartupInitializerReturn);
                #[cfg(test)]
                tests::record(tests::Transition::Return(slot, def.body, function));
                #[cfg(test)]
                tests::observe_pair_table(slot, &value);
                #[cfg(test)]
                let observed = tests::capture_dense_publication(slot, &value);
                eval.put_slot(0, slot, value, def.span)?;
                #[cfg(test)]
                tests::record_dense_publication(observed);
                eval.record(Event::VmStartupInitializerPublication);
                #[cfg(test)]
                tests::record(tests::Transition::Publish(slot, def.body, function));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
