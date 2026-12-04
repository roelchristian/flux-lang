//! Immutable, image-local coordinates recovered after executable verification.
//! Actual ready values and numerical eligibility are checked anew on entry.
use super::{ExecutableModule, ExecutionIr, FunctionId, Origin, Pc};
use crate::hir::executable::ReadyPackedEntry;

#[derive(Clone, Copy)]
pub(super) enum ReadyEntry {
    Body(ReadyPackedEntry),
    StartupComparison(ReadyPackedEntry),
}

pub(super) struct OwnedReadyEntry {
    owner: FunctionId,
    at: Pc,
    site: ReadyEntry,
}

impl OwnedReadyEntry {
    pub(super) fn checked(
        ir: ExecutionIr<'_>,
        code: &ExecutableModule,
        owner: FunctionId,
    ) -> Option<Self> {
        if !code.islands() {
            return None;
        }
        let function = code.functions.get(owner.0 as usize)?;
        let at = function.start;
        let site = match function.origin {
            Origin::Named { .. } => code
                .ready_packed_entry(ir.program(), owner, at)
                .map(ReadyEntry::Body),
            Origin::Initializer { .. } => code
                .startup_ready_comparison(ir, owner, at)
                .map(ReadyEntry::StartupComparison),
            _ => None,
        }?;
        Some(Self { owner, at, site })
    }
}

pub(super) struct ReadyEntries(Box<[OwnedReadyEntry]>);

impl ReadyEntries {
    pub(super) fn from_ordered(entries: Vec<OwnedReadyEntry>) -> Self {
        debug_assert!(entries.windows(2).all(|w| w[0].owner.0 < w[1].owner.0));
        Self(entries.into_boxed_slice())
    }

    pub(super) fn get(&self, owner: FunctionId, at: Pc) -> Option<ReadyEntry> {
        let entry = match self.0.as_ref() {
            [] => return None,
            [only] => only,
            entries => {
                &entries[entries
                    .binary_search_by_key(&owner.0, |entry| entry.owner.0)
                    .ok()?]
            }
        };
        (entry.owner == owner && entry.at == at).then_some(entry.site)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, semantic, ExecutionBackend, FsInput, RuntimeOptions};

    const SHORT: &str =
        include_str!("../../../../benchmarks/qualification/transitus/ready-entry-short.flx");
    const STARTUP: &str =
        include_str!("../../../../benchmarks/initium_ii/eager-fused-comparison.flx");

    fn coordinates(
        entry: ReadyEntry,
    ) -> (bool, crate::hir::ExprId, crate::hir::executable::Reg, Pc) {
        let (startup, site) = match entry {
            ReadyEntry::Body(site) => (false, site),
            ReadyEntry::StartupComparison(site) => (true, site),
        };
        (startup, site.origin, site.dest, site.finish)
    }

    fn indexed(source: &str, backend: ExecutionBackend) -> Option<(usize, usize)> {
        let syntax = parser::parse(source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let images = super::super::admit(ir.program(), backend)
            .unwrap_or_else(|_| panic!("unexpected executable admission error for {backend:?}"))?;
        let mut counts = (0, 0);
        for image in images.scalar.iter().flatten() {
            let code = &image.code;
            for (i, function) in code.functions.iter().enumerate() {
                let id = FunctionId(i as u32);
                let expected = code
                    .ready_packed_entry(ir.program(), id, function.start)
                    .map(ReadyEntry::Body)
                    .or_else(|| {
                        code.startup_ready_comparison(ir, id, function.start)
                            .map(ReadyEntry::StartupComparison)
                    });
                let actual = image.ready_entries.get(id, function.start);
                assert_eq!(actual.map(coordinates), expected.map(coordinates));
                assert!(image
                    .ready_entries
                    .get(id, Pc(function.start.0 + 1))
                    .is_none());
                match actual {
                    Some(ReadyEntry::Body(_)) => counts.0 += 1,
                    Some(ReadyEntry::StartupComparison(_)) => counts.1 += 1,
                    None => {}
                }
            }
            assert!(image
                .ready_entries
                .get(FunctionId(u32::MAX), Pc(0))
                .is_none());
        }
        Some(counts)
    }

    #[test]
    fn ready_index_preserves_exact_admitted_coordinates_in_each_image() {
        let two_owners = format!(
            "other(a:array[r]):array[b] := <= a (-: a)\n{SHORT}    ! print (,. (other sample))\n"
        );
        for backend in [ExecutionBackend::Vm, ExecutionBackend::Preview] {
            let (bodies, startup) = indexed(SHORT, backend).expect("short ready image");
            assert!(bodies > 0);
            assert_eq!(startup, 0);
            let (two_bodies, startup) = indexed(&two_owners, backend).expect("dual ready image");
            assert_eq!(two_bodies, bodies * 2);
            assert_eq!(startup, 0);
            let no_ready = SHORT
                .replace("<= (-: a) a", "a")
                .replace("array[b]", "array[r]");
            assert_eq!(indexed(&no_ready, backend), Some((0, 0)));
        }
        assert_eq!(indexed(STARTUP, ExecutionBackend::Vm), Some((0, 1)));
        // Legacy Preview admits no image for this complete startup fixture.
        // That differs from admitting an image with an empty ready index.
        assert_eq!(indexed(STARTUP, ExecutionBackend::Preview), None);
    }

    #[test]
    fn ready_index_keeps_short_repeated_calls_dynamic_across_policy_changes() {
        let syntax = parser::parse(SHORT).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        // Reuse exactly the same HIR admission, first with optimisation on,
        // then off, then back on. A ready result is not an image property.
        for optimize in [true, false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    let mut out = Vec::new();
                    let (exit, metrics, numerical) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut out,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                        .unwrap();
                    (exit.status, out, metrics, numerical.unwrap().work_units)
                })
            };
            let (status, output, metrics, work) = run(ExecutionBackend::Vm);
            let (reference_status, reference_output, _, reference_work) =
                run(ExecutionBackend::Hir);
            assert_eq!(status, reference_status);
            assert_eq!(output, b"[1b 0b]\n");
            assert_eq!(output, reference_output);
            assert_eq!(work, reference_work);
            assert_eq!(
                metrics.vm_ready_packed_commits,
                if optimize { 256 } else { 0 }
            );
            assert_eq!(metrics.vm_ready_packed_replays, 0);
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
        }
    }
}
