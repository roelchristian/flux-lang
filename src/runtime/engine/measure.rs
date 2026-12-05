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

        pub(super) struct Counters([Cell<usize>; WIDTH]);

        impl Default for Counters {
            fn default() -> Self {
                Self([const { Cell::new(0) }; WIDTH])
            }
        }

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
    hir_fallback_dispatches: HirFallbackDispatch,
    hir_root_action_entries: HirRootActionEntry,
    vm_unsupported_routes: VmUnsupportedRoute,
    vm_image_entries: VmImageEntry,
    vm_startup_callable_installs: VmStartupCallableInstall,
    vm_startup_initializer_entries: VmStartupInitializerEntry,
    vm_startup_initializer_returns: VmStartupInitializerReturn,
    vm_startup_initializer_publications: VmStartupInitializerPublication,
    vm_startup_numeric_calls: VmStartupNumericCall,
    vm_startup_packed_range_forms: VmStartupPackedRangeForm,
    vm_startup_ready_compare_attempts: VmStartupReadyCompareAttempt,
    vm_startup_ready_compare_commits: VmStartupReadyCompareCommit,
    vm_startup_ready_compare_replays: VmStartupReadyCompareReplay,
    vm_root_action_constructed: VmRootActionConstructed,
    vm_root_action_forced: VmRootActionForced,
    vm_root_local_binds: VmRootLocalBind,
    vm_nested_action_constructed: VmNestedActionConstructed,
    vm_inert_suspensions: VmInertSuspension,
    vm_nested_action_entered: VmNestedActionEntered,
    vm_finalization_returns: VmFinalizationReturned,
    vm_nested_action_returned: VmNestedActionReturned,
    vm_context_action_constructed: VmContextActionConstructed,
    vm_context_action_forced: VmContextActionForced,
    vm_context_callback_entered: VmContextCallbackEntered,
    vm_context_callback_returned: VmContextCallbackReturned,
    vm_context_child_entered: VmContextChildEntered,
    vm_context_child_returned: VmContextChildReturned,
    vm_context_action_returned: VmContextActionReturned,
    vm_owned_stream_collects: VmOwnedStreamCollect,
    vm_owned_stream_folds: VmOwnedStreamFold,
    vm_stream_fold_publications: VmStreamFoldPublication,
    vm_stream_pulls: VmStreamPull,
    vm_stream_callback_entries: VmStreamCallbackEnter,
    vm_stream_callback_returns: VmStreamCallbackReturn,
    vm_stream_callback_ticket_binds: VmStreamCallbackTicketBind,
    vm_stream_callback_ticket_entries: VmStreamCallbackTicketEnter,
    vm_stream_publications: VmStreamPublication,
    vm_host_leaf_entered: VmHostLeafEntered,
    vm_host_leaf_returned: VmHostLeafReturned,
    scalar_vm_instructions: ScalarVmInstruction,
    vm_structural_projections: VmStructuralProjection,
    vm_ordinary_blocks: VmOrdinaryBlock,
    vm_ordinary_bindings: VmOrdinaryBinding,
    vm_sequence_constructions: VmSequenceConstruction,
    vm_record_constructions: VmRecordConstruction,
    vm_dictionary_constructions: VmDictionaryConstruction,
    vm_variant_constructions: VmVariantConstruction,
    vm_tuple_constructions: VmTupleConstructions,
    vm_tuple_apply_stage_entries: VmTupleApplyStageEnter,
    vm_tuple_apply_stage_returns: VmTupleApplyStageReturn,
    vm_tuple_apply_publications: VmTupleApplyPublication,
    vm_closure_constructions: VmClosureConstruction,
    vm_named_reifications: VmNamedReification,
    vm_contextual_injections: VmContextualInjection,
    vm_owned_capture_reads: VmOwnedCaptureRead,
    vm_linked_capture_reads: VmLinkedCaptureRead,
    vm_compact_body_entries: VmCompactBodyEntry,
    vm_evidence_declines: VmEvidenceDecline,
    vm_direct_calls: VmDirectCall,
    vm_inline_scalar_calls: VmInlineScalarCall,
    vm_indirect_calls: VmIndirectCall,
    vm_register_calls: VmRegisterCall,
    vm_borrowed_small_direct_calls: VmBorrowedSmallDirectCall,
    vm_borrowed_small_indirect_calls: VmBorrowedSmallIndirectCall,
    vm_partial_calls: VmPartialCall,
    vm_tail_transfers: VmTailTransfer,
    vm_input_shape_guards: VmInputShapeGuard,
    vm_shape_calls: VmShapeCall,
    vm_shape_returns: VmShapeReturn,
    vm_seeded_sites: VmSeededSite,
    vm_seeded_prefix_entries: VmSeededPrefixEnter,
    vm_seeded_prefix_returns: VmSeededPrefixReturn,
    vm_seeded_element_entries: VmSeededElementEnter,
    vm_seeded_element_returns: VmSeededElementReturn,
    vm_seeded_fold_body_returns: VmSeededFoldBodyReturn,
    vm_seeded_fold_publications: VmSeededFoldPublication,
    vm_seeded_scan_publications: VmSeededScanPublication,
    vm_fold_callback_resumes: VmFoldCallbackResume,
    vm_fold_callback_vm_returns: VmFoldCallbackVmReturn,
    vm_closed_optional_calls: VmClosedOptional,
    vm_native_leaf_calls: VmNativeLeafCall,
    vm_native_value_transports: VmNativeValueTransport,
    vm_native_host_constructor_calls: VmNativeHostConstructorCall,
    vm_deferred_plan_constructions: VmDeferredPlanConstruction,
    vm_map_owned: VmOwnedMap,
    vm_contextual_map_selections: VmContextualMapSelection,
    vm_map_callback_entries: VmMapCallbackEnter,
    vm_map_callback_returns: VmMapCallbackReturn,
    vm_map_publications: VmMapPublication,
    vm_sort_owned: VmOwnedSort,
    vm_grade_callback_entries: VmGradeCallbackEnter,
    vm_grade_callback_returns: VmGradeCallbackReturn,
    vm_grade_publications: VmGradePublication,
    vm_partial_context_callback_entries: VmPartialContextCallbackEnter,
    vm_partial_context_callback_returns: VmPartialContextCallbackReturn,
    vm_partial_context_publications: VmPartialContextPublication,
    vm_sequence_applicative_callback_entries: VmSequenceApplicativeCallbackEnter,
    vm_dictionary_comprehension_callback_entries: VmDictionaryComprehensionCallbackEnter,
    vm_sequence_applicative_callback_returns: VmSequenceApplicativeCallbackReturn,
    vm_dictionary_comprehension_callback_returns: VmDictionaryComprehensionCallbackReturn,
    vm_sequence_applicative_publications: VmSequenceApplicativePublication,
    vm_dictionary_comprehension_publications: VmDictionaryComprehensionPublication,
    vm_sort_callback_entries: VmSortCallbackEnter,
    vm_sort_callback_returns: VmSortCallbackReturn,
    vm_sort_publications: VmSortPublication,
    vm_sequence_bind_owned: VmOwnedSequenceBind,
    vm_sequence_bind_callback_entries: VmSequenceBindCallbackEnter,
    vm_sequence_bind_callback_returns: VmSequenceBindCallbackReturn,
    vm_sequence_bind_publications: VmSequenceBindPublication,
    vm_join_owned: VmOwnedJoin,
    vm_join_callback_entries: VmJoinCallbackEnter,
    vm_join_callback_returns: VmJoinCallbackReturn,
    vm_join_publications: VmJoinPublication,
    vm_filter_owned: VmOwnedFilter,
    vm_dropna_owned: VmOwnedDropNa,
    vm_dropna_callback_entries: VmDropNaCallbackEnter,
    vm_dropna_callback_returns: VmDropNaCallbackReturn,
    vm_dropna_publications: VmDropNaPublication,
    vm_filter_callback_entries: VmFilterCallbackEnter,
    vm_filter_callback_returns: VmFilterCallbackReturn,
    vm_filter_publications: VmFilterPublication,
    vm_table_select_owned: VmOwnedTableSelect,
    vm_distinct_by_owned: VmOwnedDistinctBy,
    vm_distinct_by_callback_entries: VmDistinctByCallbackEnter,
    vm_distinct_by_callback_returns: VmDistinctByCallbackReturn,
    vm_distinct_by_publications: VmDistinctByPublication,
    vm_group_summary_owned: VmOwnedGroupSummary,
    vm_group_summary_callback_entries: VmGroupSummaryCallbackEnter,
    vm_group_summary_callback_returns: VmGroupSummaryCallbackReturn,
    vm_group_summary_publications: VmGroupSummaryPublication,
    vm_group_owned: VmOwnedGroup,
    vm_group_callback_entries: VmGroupCallbackEnter,
    vm_group_callback_returns: VmGroupCallbackReturn,
    vm_group_publications: VmGroupPublication,
    vm_window_column_owned: VmOwnedWindowColumn,
    vm_window_column_callback_entries: VmWindowColumnCallbackEnter,
    vm_window_column_callback_returns: VmWindowColumnCallbackReturn,
    vm_window_column_publications: VmWindowColumnPublication,
    vm_table_select_callback_entries: VmTableSelectCallbackEnter,
    vm_table_select_callback_returns: VmTableSelectCallbackReturn,
    vm_table_select_publications: VmTableSelectPublication,
    vm_table_reshape_owned: VmOwnedTableReshape,
    vm_table_reshape_callback_entries: VmTableReshapeCallbackEnter,
    vm_table_reshape_callback_returns: VmTableReshapeCallbackReturn,
    vm_table_reshape_publications: VmTableReshapePublication,
    vm_pairwise_callback_entries: VmPairwiseCallbackEnter,
    vm_pairwise_callback_returns: VmPairwiseCallbackReturn,
    vm_pairwise_publications: VmPairwisePublication,
    vm_cell_map_callback_entries: VmCellMapCallbackEnter,
    vm_cell_map_callback_returns: VmCellMapCallbackReturn,
    vm_cell_map_publications: VmCellMapPublication,
    vm_axis_reduction_callback_entries: VmAxisReductionCallbackEnter,
    vm_axis_reduction_callback_returns: VmAxisReductionCallbackReturn,
    vm_axis_reduction_publications: VmAxisReductionPublication,
    vm_derived_contraction_callback_entries: VmDerivedContractionCallbackEnter,
    vm_derived_contraction_callback_returns: VmDerivedContractionCallbackReturn,
    vm_derived_contraction_publications: VmDerivedContractionPublication,
    vm_multi_input_callback_entries: VmMultiInputCallbackEnter,
    vm_multi_input_callback_returns: VmMultiInputCallbackReturn,
    vm_multi_input_publications: VmMultiInputPublication,
    vm_record_update_owned: VmOwnedRecordUpdate,
    vm_record_update_callback_entries: VmRecordUpdateCallbackEnter,
    vm_record_update_callback_returns: VmRecordUpdateCallbackReturn,
    vm_record_update_publications: VmRecordUpdatePublication,
    vm_inclusive_scan_owned: VmOwnedInclusiveScan,
    vm_inclusive_scan_callback_entries: VmInclusiveScanCallbackEnter,
    vm_inclusive_scan_callback_returns: VmInclusiveScanCallbackReturn,
    vm_inclusive_scan_publications: VmInclusiveScanPublication,
    vm_sequence_reduce_owned: VmOwnedSequenceReduce,
    vm_sequence_reduce_callback_entries: VmSequenceReduceCallbackEnter,
    vm_sequence_reduce_callback_returns: VmSequenceReduceCallbackReturn,
    vm_sequence_reduce_publications: VmSequenceReducePublication,
    vm_exact_root_reads: VmExactRootRead,
    vm_native_spectrum_calls: VmNativeSpectrumCall,
    vm_match_selected: VmMatchSelected,
    vm_match_dispatched: VmMatchDispatched,
    vm_recover_dispatched: VmRecoverDispatched,
    vm_recover_success: VmRecoverSuccess,
    vm_boundary_success: VmBoundarySuccess,
    vm_boundary_caught: VmBoundaryCaught,
    vm_raise: VmRaise,
    vm_propagate: VmPropagate,
    vm_recover_selected: VmRecoverSelected,
    vm_ready_packed_commits: VmReadyPackedCommit,
    vm_staged_packed_commits: VmStagedPackedCommit,
    vm_ready_packed_replays: VmReadyPackedReplay,
    nucleus_array_calls: NucleusArrayCall,
    vm_owned_query_materialize: VmOwnedQueryMaterialize,
    vm_query_callback_entries: VmQueryCallbackEnter,
    vm_query_callback_returns: VmQueryCallbackReturn,
    vm_query_publications: VmQueryPublication,
    vm_owned_sequence_traversals: VmOwnedTraversal,
    vm_traversal_callback_entries: VmTraversalCallbackEnter,
    vm_numerical_callback_entries: VmNumericalCallbackEnter,
    vm_traversal_callback_returns: VmTraversalCallbackReturn,
    vm_numerical_callback_returns: VmNumericalCallbackReturn,
    vm_traversal_publications: VmTraversalPublication,
    vm_numerical_publications: VmNumericalPublication,
    vm_owned_spectral_calls: VmOwnedSpectral,
    vm_spectral_callback_entries: VmSpectralCallbackEnter,
    vm_spectral_callback_returns: VmSpectralCallbackReturn,
    vm_spectral_publications: VmSpectralPublication,
    nucleus_relational_calls: NucleusRelationalCall,
    nucleus_stream_calls: NucleusStreamCall,
    packed_matrix_products: PackedMatrixProduct,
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
