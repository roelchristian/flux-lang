//! Developer-only dispatch census. Kept in the unit-test build: reports are
//! not part of the interpreter, executable format, CLI, or timing harness.
use super::{ExprId, FunctionId, Instruction, Pc, Reg};
use crate::hir::executable::Located;
use std::cell::RefCell;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Opcode {
    Enter,
    Constant,
    Read,
    Reference,
    Resolve,
    Call,
    BranchFalse,
    OptionalDefault,
    TailArm,
    Move,
    Jump,
    Finish,
    Return,
    RootLocal,
    Structural,
    Action,
    Recovery,
}

impl Opcode {
    const ALL: [Self; 17] = [
        Self::Enter,
        Self::Constant,
        Self::Read,
        Self::Reference,
        Self::Resolve,
        Self::Call,
        Self::BranchFalse,
        Self::OptionalDefault,
        Self::TailArm,
        Self::Move,
        Self::Jump,
        Self::Finish,
        Self::Return,
        Self::RootLocal,
        Self::Structural,
        Self::Action,
        Self::Recovery,
    ];

    fn boundary(self) -> bool {
        matches!(
            self,
            Self::Resolve
                | Self::Call
                | Self::BranchFalse
                | Self::OptionalDefault
                | Self::TailArm
                | Self::Jump
                | Self::Return
                | Self::RootLocal
                | Self::Structural
                | Self::Action
                | Self::Recovery
        )
    }
}

#[derive(Clone, Copy)]
pub(super) struct Site {
    opcode: Opcode,
    function: FunctionId,
    pc: Pc,
    source: ExprId,
    register: Option<Reg>,
}

impl Site {
    pub(super) fn new(function: FunctionId, pc: Pc, instruction: &Located) -> Self {
        use Opcode as O;
        let (opcode, register) = match instruction.op {
            Instruction::Enter => (O::Enter, None),
            Instruction::Constant { dest, .. } => (O::Constant, Some(dest)),
            Instruction::Read { dest, .. } => (O::Read, Some(dest)),
            Instruction::Reference { .. } => (O::Reference, None),
            Instruction::Resolve(_) => (O::Resolve, None),
            Instruction::Call { .. } => (O::Call, None),
            Instruction::BranchFalse { .. } => (O::BranchFalse, None),
            Instruction::OptionalDefault { .. } => (O::OptionalDefault, None),
            Instruction::TailArm => (O::TailArm, None),
            Instruction::Move { .. } => (O::Move, None),
            Instruction::Jump(_) => (O::Jump, None),
            Instruction::Finish(reg) => (O::Finish, Some(reg)),
            Instruction::Return(_) => (O::Return, None),
            Instruction::PrepareRootLocal { .. }
            | Instruction::StoreRootLocal { .. }
            | Instruction::ReadRootLocal { .. } => (O::RootLocal, None),
            Instruction::Construct(_)
            | Instruction::Capture(_)
            | Instruction::BeginTuple { .. }
            | Instruction::PushTuple { .. }
            | Instruction::FinishTuple { .. }
            | Instruction::Project { .. } => (O::Structural, None),
            Instruction::Action(_)
            | Instruction::SuspendBlock { .. }
            | Instruction::ForceBlock { .. }
            | Instruction::ConstructHostLeaf { .. }
            | Instruction::ForceHostLeaf { .. } => (O::Action, None),
            Instruction::Control(_)
            | Instruction::EnterRecoveryArm
            | Instruction::WrapScalarResult { .. }
            | Instruction::RecoverScalarResult { .. } => (O::Recovery, None),
        };
        Self {
            opcode,
            function,
            pc,
            source: instruction.source,
            register,
        }
    }

    fn linear_to(self, next: Self) -> bool {
        self.function == next.function
            && self.pc.0.checked_add(1) == Some(next.pc.0)
            && !self.opcode.boundary()
            && !next.opcode.boundary()
    }

    // This is only an envelope for experiments, not permission to combine
    // the operations. The charge, lookup/literal error, value/exit guard and
    // source must still occur in that order at their original checkpoints.
    fn leaf_candidate_to(self, next: Self) -> bool {
        use Opcode::*;
        self.source == next.source
            && match (self.opcode, next.opcode) {
                (Enter, Constant | Read) => next.register.is_some(),
                (Constant | Read, Finish) => {
                    self.register.is_some() && self.register == next.register
                }
                _ => false,
            }
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
struct Pair {
    adjacent: usize,
    linear: usize,
    leaf_candidate: usize,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct Report {
    dispatches: usize,
    streams: usize,
    pairs: [[Pair; Opcode::ALL.len()]; Opcode::ALL.len()],
}

impl Report {
    fn record(&mut self, previous: Option<Site>, here: Site) {
        self.dispatches += 1;
        let Some(previous) = previous else {
            self.streams += 1;
            return;
        };
        let row = &mut self.pairs[previous.opcode as usize][here.opcode as usize];
        row.adjacent += 1;
        if previous.linear_to(here) {
            row.linear += 1;
            if previous.leaf_candidate_to(here) {
                row.leaf_candidate += 1;
            }
        }
    }

    fn show(&self, fixture: &str, optimize: bool, vm_enabled: bool) {
        let status = if !vm_enabled {
            "vm_disabled"
        } else if self.dispatches == 0 {
            "no_vm_dispatch"
        } else {
            "observed"
        };
        println!(
            "opcode-profile-v1\t{fixture}\t{optimize}\t{status}\t{}\t{}",
            self.dispatches, self.streams
        );
        for left in Opcode::ALL {
            for right in Opcode::ALL {
                let row = &self.pairs[left as usize][right as usize];
                if row.adjacent != 0 {
                    println!(
                        "opcode-pair-v1\t{fixture}\t{optimize}\t{left:?}\t{right:?}\t{}\t{}\t{}",
                        row.adjacent, row.linear, row.leaf_candidate
                    );
                }
            }
        }
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Report>> = const { RefCell::new(None) };
}

pub(super) fn active() -> bool {
    ACTIVE.with(|current| current.borrow().is_some())
}

pub(super) fn observe(previous: Option<Site>, site: Site) {
    ACTIVE.with_borrow_mut(|current| {
        if let Some(profile) = current {
            profile.record(previous, site);
        }
    });
}

pub(super) fn survey<T>(run: impl FnOnce() -> T) -> (T, Report) {
    struct Restore(Option<Report>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.replace(self.0.take());
        }
    }
    let _restore = Restore(ACTIVE.replace(Some(Report::default())));
    let result = run();
    (result, ACTIVE.take().expect("scoped opcode profile"))
}

#[test]
fn candidate_envelope_rejects_mismatches_and_marks_only_linear_authored_leaves() {
    use Opcode::*;
    let start = Site {
        opcode: Enter,
        function: FunctionId(1),
        pc: Pc(20),
        source: ExprId(10),
        register: None,
    };
    let value = Site {
        opcode: Constant,
        pc: Pc(21),
        register: Some(Reg(4)),
        ..start
    };
    let finish = Site {
        opcode: Finish,
        pc: Pc(22),
        ..value
    };
    let leaf = |first, second| {
        let mut trace = Report::default();
        trace.record(None, first);
        trace.record(Some(first), second);
        trace.pairs[first.opcode as usize][second.opcode as usize].leaf_candidate
    };
    assert_eq!(leaf(start, value), 1);
    assert_eq!(leaf(value, finish), 1);
    for wrong in [
        Site {
            pc: Pc(41),
            ..value
        },
        Site {
            function: FunctionId(2),
            ..value
        },
        Site {
            source: ExprId(11),
            ..value
        },
        Site {
            opcode: Reference,
            ..value
        },
        Site {
            opcode: BranchFalse,
            ..value
        },
        Site {
            register: None,
            ..value
        },
    ] {
        assert_eq!(leaf(start, wrong), 0);
    }
    assert_eq!(
        leaf(
            value,
            Site {
                register: Some(Reg(5)),
                ..finish
            }
        ),
        0
    );
    for opcode in [
        Resolve,
        Call,
        BranchFalse,
        TailArm,
        Jump,
        Return,
        RootLocal,
        Structural,
        Action,
        Recovery,
    ] {
        assert!(!(Site { opcode, ..start }).linear_to(value));
        assert!(!start.linear_to(Site { opcode, ..value }));
    }
}

#[test]
fn opcode_profile_keeps_actual_expanded_image_cells_as_barriers() {
    use Opcode::*;
    let start = Site::new(
        FunctionId(0),
        Pc(0),
        &Located {
            source: ExprId(0),
            op: Instruction::Enter,
        },
    );
    for (op, expected) in [
        (
            Instruction::ReadRootLocal {
                dest: Reg(0),
                slot: 0,
            },
            RootLocal,
        ),
        (Instruction::FinishTuple { dest: Reg(0) }, Structural),
        (
            Instruction::ForceBlock {
                dest: Reg(0),
                action: Reg(1),
                function: FunctionId(1),
            },
            Action,
        ),
        (Instruction::EnterRecoveryArm, Recovery),
        (
            Instruction::RecoverScalarResult {
                dest: Reg(0),
                result: Reg(1),
                handler: ExprId(0),
                success: Pc(2),
            },
            Recovery,
        ),
    ] {
        let boundary = Site::new(
            FunctionId(0),
            Pc(1),
            &Located {
                source: ExprId(0),
                op,
            },
        );
        let finish = Site::new(
            FunctionId(0),
            Pc(2),
            &Located {
                source: ExprId(0),
                op: Instruction::Finish(Reg(0)),
            },
        );
        assert_eq!(boundary.opcode, expected);
        assert!(!start.linear_to(boundary));
        assert!(!boundary.linear_to(finish));
    }
}

#[test]
fn profiler_is_opt_in_and_unwind_safe() {
    assert!(!active());
    let ((), outer) = survey(|| {
        assert!(active());
        let failure = std::panic::catch_unwind(|| survey(|| panic!("stop nested profile")));
        assert!(failure.is_err());
        assert!(active());
    });
    assert_eq!(outer.dispatches, 0);
    assert!(!active());
}

#[test]
fn registrum_opcode_pair_survey() {
    use crate::{semantic::Mode, RuntimeOptions};
    let cases = [
        ("arith", "poly(x:z):z := + (* x x) (* 3z x)\n!^ =>\n    ! print poly 7z\n", "70\n"),
        ("recursion", "sum(x:n):n := ? =>\n    = x 0n : 0n\n    _ : + x (sum (- x 1n))\n!^ =>\n    ! print sum 11n\n", "66\n"),
        ("short_circuit", "pick(x:q):q := ? =>\n    = x 0q : 7q\n    _ : / 1q x\n!^ =>\n    ! print pick 0q\n", "7\n"),
        // Interpolation uses the complete image. Preview exercises the reference path.
        ("fallback", "<< num\nxs := num.interp [] [] 0.5r\n!^ =>\n    ! print xs\n", "err badparams\n"),
    ];
    for optimize in [false, true] {
        let normal = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        for (label, source, expected) in cases {
            let program = crate::parser::parse(source).unwrap();
            let prepared = crate::semantic::prepare(&program, Mode::Script).unwrap();
            let run = |vm, options| {
                super::with_registrum(vm, || {
                    let mut output = Vec::new();
                    let result = prepared
                        .run_with_host_execution_metrics(
                            &mut crate::FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                            true,
                        )
                        .map(|(exit, metrics, cost)| {
                            (
                                exit.status,
                                metrics.scalar_vm_instructions,
                                cost.unwrap().work_units,
                                metrics.hir_fallback_dispatches,
                                metrics.vm_startup_initializer_publications,
                            )
                        });
                    (output, result)
                })
            };
            let (unprofiled_stdout, unprofiled) = run(true, normal);
            let ((stdout, vm), profile) = survey(|| run(true, normal));
            let ((reference_stdout, reference), control) = survey(|| run(false, normal));
            let (status, dispatches, work, fallback, startup) = vm.unwrap();
            assert_eq!(status, 0, "{label}");
            assert_eq!(stdout, expected.as_bytes(), "{label}");
            assert_eq!(stdout, reference_stdout, "{label}");
            assert_eq!(reference.unwrap(), (status, 0, work, 0, 0), "{label}");
            assert_eq!(stdout, unprofiled_stdout);
            assert_eq!(
                (status, dispatches, work, fallback, startup),
                unprofiled.unwrap()
            );
            assert_eq!(profile.dispatches, dispatches, "{label}");
            assert_eq!(control.dispatches, 0);
            let rows = profile.pairs.iter().flatten();
            assert_eq!(
                rows.clone().map(|row| row.adjacent).sum::<usize>() + profile.streams,
                dispatches
            );
            assert!(rows
                .clone()
                .all(|row| row.leaf_candidate <= row.linear && row.linear <= row.adjacent));
            if label == "fallback" {
                assert_eq!(dispatches, 0, "fallback is not a measured route");
                assert_eq!(
                    startup, 0,
                    "fallback did not publish startup through the VM"
                );
                assert_eq!(
                    fallback, 10,
                    "explicit Preview stayed on HIR for this control"
                );
            } else {
                assert!(dispatches > 0, "{label} must enter Registrum");
                assert_eq!(
                    startup, 0,
                    "{label} must measure its authored body, not eager startup"
                );
                assert!(rows.clone().map(|row| row.leaf_candidate).sum::<usize>() > 0);
                assert!(
                    rows.clone().map(|row| row.linear).sum::<usize>()
                        < dispatches - profile.streams
                );
            }
            if label == "short_circuit" {
                let selected =
                    &profile.pairs[Opcode::BranchFalse as usize][Opcode::TailArm as usize];
                assert_eq!(selected.adjacent, 1, "the guarded VM arm was selected");
                assert_eq!(selected.linear, 0, "only observed, never assumed fusible");
                let near_limit = RuntimeOptions {
                    resources: crate::ResourcePolicy {
                        max_work: work - 1,
                        ..normal.resources
                    },
                    ..normal
                };
                let (failed, earlier) = survey(|| run(true, near_limit));
                let reference = run(false, near_limit);
                let Err(error) = &failed.1 else {
                    panic!("the prior unit of work must not suffice");
                };
                assert_eq!(failed, reference);
                assert!(error
                    .message
                    .ends_with(crate::hir_eval::resources::WORK_LIMIT));
                assert!(earlier.dispatches > 0);
            }
            profile.show(label, optimize, true);
            control.show(label, optimize, false);
        }
    }
}
