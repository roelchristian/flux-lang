//! Root binding and entry metadata, independent of body-image coverage.
//! Describing a schedule does not reserve runtime slots, call a function,
//! evaluate a global, force the entry action or grant host authority.
use super::{diagnose, Error, ExecutionIr, ExprId, Span, MAX_NODES};
use crate::hir::LayoutId;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Install {
    /// These shells alone require the host's explicit pre-install cancellation poll.
    EarlyCallable,
    GroupCallable,
    Initializer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    group: u32,
    position: u32,
    install: Install,
}

#[derive(Debug, PartialEq, Eq)]
struct Startup {
    /// The instruction's position is its admitted lexical root slot. The
    /// source definition retains the symbol, span, body and runtime policy.
    bindings: Vec<Binding>,
    /// None means finish with unit. Otherwise evaluate, then execute according
    /// to the checked entry contract (never force anything while planning).
    entry: Option<ExprId>,
}

impl Startup {
    fn lower(ir: ExecutionIr<'_>) -> Option<Self> {
        let p = ir.program();
        if p.groups.len() > MAX_NODES || p.arena.len() > MAX_NODES {
            return None;
        }
        // Admitted roots are uniquely owned nodes; this bounds both passes
        // and the size of the private instruction array, independent of calls.
        let total: usize = p.groups.iter().map(Vec::len).sum();
        let mut bindings = Vec::with_capacity(total);
        let early = p.early_callables();
        let mut push = |group: usize, position: usize, install| {
            bindings.push(Binding {
                group: group as u32,
                position: position as u32,
                install,
            });
        };
        if let Some(early) = &early {
            for &(group, position) in &early.positions {
                push(group, position, Install::EarlyCallable);
            }
        }
        for (group, definitions) in p.groups.iter().enumerate() {
            for (position, def) in definitions.iter().enumerate() {
                if !def.formals.is_empty()
                    && !early
                        .as_ref()
                        .is_some_and(|e| e.symbols.contains(&def.symbol))
                {
                    push(group, position, Install::GroupCallable);
                }
            }
            for (position, def) in definitions.iter().enumerate() {
                if def.formals.is_empty() {
                    push(group, position, Install::Initializer);
                }
            }
        }
        Some(Self {
            bindings,
            entry: p.entry,
        })
    }

    /// Consume the already independently admitted lexical addresses, rather
    /// than deriving the order again using the lowering traversal. Complete
    /// coverage plus unique slot ownership excludes both holes and duplicates.
    fn verify(&self, ir: ExecutionIr<'_>) -> Result<(), Error> {
        let p = ir.program();
        let slots = p
            .lexical_slots()
            .ok_or_else(|| diagnose(Span::default(), "missing root layout"))?;
        if self.bindings.len() != slots.width(LayoutId::ROOT) || self.entry != p.entry {
            return Err(diagnose(
                Span::default(),
                "incorrect startup extent or entry",
            ));
        }
        let early = p.early_callables();
        for (index, instruction) in self.bindings.iter().enumerate() {
            let def = p
                .groups
                .get(instruction.group as usize)
                .and_then(|group| group.get(instruction.position as usize))
                .ok_or_else(|| diagnose(Span::default(), "unowned startup binding"))?;
            let expected = if def.formals.is_empty() {
                Install::Initializer
            } else if early
                .as_ref()
                .is_some_and(|e| e.symbols.contains(&def.symbol))
            {
                Install::EarlyCallable
            } else {
                Install::GroupCallable
            };
            if !slots
                .binding(def.symbol)
                .is_some_and(|slot| slot.layout == LayoutId::ROOT && slot.index == index)
                || expected != instruction.install
            {
                return Err(diagnose(def.span, "startup binding order or role mismatch"));
            }
        }
        Ok(())
    }
}

pub(super) fn describe(ir: ExecutionIr<'_>, report: &mut String) -> Result<(), Error> {
    let Some(plan) = Startup::lower(ir) else {
        report.push_str("startup_schedule\tdeclined\n");
        return Ok(());
    };
    plan.verify(ir)?;
    let (mut early, mut grouped, mut values) = (0, 0, 0);
    for binding in &plan.bindings {
        match binding.install {
            Install::EarlyCallable => early += 1,
            Install::GroupCallable => grouped += 1,
            Install::Initializer => values += 1,
        }
    }
    let entry = if plan.entry.is_some() {
        "evaluate_then_execute"
    } else {
        "unit"
    };
    write!(report, "startup_schedule\tvalidated\nstartup_early_callables\t{}\nstartup_group_callables\t{}\nstartup_initializers\t{}\nstartup_entry\t{entry}\n", early, grouped, values).expect("writing to String");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::{prepare, Mode};

    #[test]
    fn schedule_is_checked_against_imported_slots_and_reference_outcome() {
        let loaded = crate::modules::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/modules/geometry/demo.flx"
        ))
        .unwrap();
        let prepared = loaded.prepare(Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut plan = Startup::lower(ir).unwrap();
        plan.verify(ir).unwrap();
        assert_eq!(Startup::lower(ir).unwrap(), plan);
        assert!(plan
            .bindings
            .iter()
            .any(|b| b.install == Install::Initializer));
        assert!(plan
            .bindings
            .iter()
            .any(|b| b.install == Install::GroupCallable));
        let output = prepared.run().unwrap();
        assert_eq!(output.status, 0);
        assert_eq!(output.stdout, "(12, 14, 60)\n");
        plan.bindings.swap(0, 1);
        assert!(plan.verify(ir).is_err());
        plan.bindings.swap(0, 1);
        let original = plan.bindings[0];
        plan.bindings[0].position = u32::MAX;
        assert!(plan.verify(ir).is_err());
        plan.bindings[0] = original;
        plan.bindings[1] = plan.bindings[0];
        assert!(plan.verify(ir).is_err());
    }

    #[test]
    fn inspection_does_not_run_failing_initializers_or_entry() {
        let src = "first := / 1q 0q\nsecond := / 2q 0q\n!^ =>\n    ! print 5z\n";
        let syntax = crate::parser::parse(src).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut plan = Startup::lower(ir).unwrap();
        plan.verify(ir).unwrap();
        assert_eq!(plan.bindings.len(), 2);
        let fail = prepared.run().unwrap_err();
        assert!(fail.message.contains("zero"), "{fail:?}");
        assert_eq!(fail.start, src.find('/').unwrap());
        plan.entry = Some(ir.program().groups[0][0].body);
        assert!(plan.verify(ir).is_err());
        plan.entry = None;
        assert!(plan.verify(ir).is_err());
        plan.entry = ir.program().entry;
        plan.bindings[0].install = Install::GroupCallable;
        assert!(plan.verify(ir).is_err());
        plan.bindings[0].install = Install::Initializer;
        plan.bindings.pop();
        assert!(plan.verify(ir).is_err());
    }

    #[test]
    fn forward_scc_is_installed_before_dependent_value_even_without_an_entry() {
        let src = "result := even base\nbase := 4n\neven(x:n):b := ? (= x 0) 1b (odd (- x 1))\nodd(x:n):b := ? (= x 0) 0b (even (- x 1))\n";
        let syntax = crate::parser::parse(src).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut plan = Startup::lower(ir).unwrap();
        plan.verify(ir).unwrap();
        assert_eq!(plan.entry, None);
        let peers: Vec<_> = plan
            .bindings
            .iter()
            .filter(|b| b.install == Install::GroupCallable)
            .collect();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].group, peers[1].group);
        assert_eq!(plan.bindings.last().unwrap().install, Install::Initializer);
        assert_eq!(prepared.run().unwrap().status, 0);
        plan.entry = Some(ExprId(0));
        assert!(plan.verify(ir).is_err());
    }

    #[test]
    fn installed_early_shell_is_distinct_from_group_binding() {
        let src = r#"box[~a] ::
    | boxed ~a
inc(x:z):z := + x 1z
sample : box[z] := @: &inc (boxed 6z)
functor box ::
    map := &mapper
mapper(f: ~a -> ~b, item: box[~a]): box[~b] := ?= item =>
    boxed x : boxed (@ f x)
!^ =>
    ! print sample
"#;
        let syntax = crate::parser::parse(src).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut plan = Startup::lower(ir).unwrap();
        plan.verify(ir).unwrap();
        assert_eq!(plan.bindings[0].install, Install::EarlyCallable);
        assert!(prepared.run().unwrap().stdout.contains('7'));
        plan.bindings[0].install = Install::GroupCallable;
        assert!(plan.verify(ir).is_err());
    }
}
