//! Opt-in developer counters for architectural measurements. These events
//! are descriptive, never resource charges or an application ABI.
use std::cell::Cell;

macro_rules! counters {
    ($($name:ident: $variant:ident,)+) => {
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
        #[non_exhaustive]
        pub struct ExecutionMetrics {
            $(pub $name: usize,)+
        }

        pub(super) enum Event {
            $($variant,)+
        }

        const WIDTH: usize = [$(stringify!($variant)),+].len();

        #[derive(Default)]
        pub(super) struct Counters([Cell<usize>; WIDTH]);

        impl Counters {
            #[inline]
            pub(super) fn record(&self, event: Event) {
                let count = &self.0[event as usize];
                count.set(count.get().saturating_add(1));
            }

            pub(super) fn snapshot(&self) -> ExecutionMetrics {
                ExecutionMetrics {
                    $($name: self.0[Event::$variant as usize].get(),)+
                }
            }
        }

        impl ExecutionMetrics {
            /// Tab-separated, machine-readable developer metrics.
            pub fn show(self) -> String {
                let mut report = String::new();
                use std::fmt::Write as _;
                $(
                    writeln!(&mut report, "{}\t{}", stringify!($name), self.$name)
                        .expect("writing to a String cannot fail");
                )+
                report
            }
        }
    };
}

counters! {
    hir_dispatches: HirDispatch,
    scalar_vm_instructions: ScalarVmInstruction,
    vm_direct_calls: VmDirectCall,
    vm_indirect_calls: VmIndirectCall,
    vm_register_calls: VmRegisterCall,
    vm_partial_calls: VmPartialCall,
    vm_tail_transfers: VmTailTransfer,
    lexical_lookups: LexicalLookup,
    lexical_frame_probes: LexicalProbe,
    lexical_slot_reads: LexicalSlotRead,
    lexical_symbol_lookups: LexicalSymbolLookup,
    reused_lexical_slot_buffers: ReusedLexicalSlots,
    lexical_value_clones: LexicalClone,
    type_queries: TypeQuery,
    type_evidence_hits: TypeEvidence,
    instance_frames: InstanceFrame,
    compact_instance_frames: CompactInstanceFrame,
    structural_instance_frames: StructuralInstanceFrame,
    structural_instance_calls: StructuralInstanceCall,
    closed_instance_calls: ClosedInstanceCall,
    call_preparations: PrepareCall,
    direct_value_buffers: DirectValueBuffer,
    checked_unary_value_buffers: UnaryValueBuffer,
    partial_backings: PartialBacking,
    shared_callable_copies: SharedCallableCopy,
    user_closure_builds: UserClosure,
    owned_capture_environments: OwnedCapture,
    owned_capture_reclaims: OwnedCaptureReclaim,
    inline_user_value_bundles: InlineUserValues,
    inline_user_type_bundles: InlineUserTypes,
    elided_scalar_prefixes: ElidedScalarPrefix,
}
