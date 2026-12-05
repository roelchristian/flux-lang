//! Host-selected resource limits and scoped allocation accounting.
use crate::{
    diagnostic::{Category, Diagnostic, Span},
    Error,
};
use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    rc::Rc,
};

mod map;
// Keep the ownership proof off production paths until Pondus supplies a
// distinct policy for idle retained capacity.
#[cfg(test)]
mod scratch;
mod shared;
pub(super) use map::TrackedMap;
pub(super) use shared::{SharedValues, ValueBuilder};

pub(crate) const RANK_CEILING: usize = crate::core::shape::MAX_RANK;
pub(crate) const DEPTH_CEILING: u16 = 128;
pub(super) const TRACKED_MEMORY_LIMIT: &str = "tracked runtime memory limit exceeded";

/// Independent resource ceilings for one execution. A configuration is
/// validated before evaluation starts. Memory covers instrumented buffers,
/// not the process's total resident memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResourcePolicy {
    pub max_rank: usize,
    pub max_elements: usize,
    pub max_memory: usize,
    pub max_work: usize,
    pub max_exact_bits: u64,
    pub max_numeric_iterations: usize,
    pub max_depth: u16,
}

impl ResourcePolicy {
    const DEFAULT: Self = Self {
        max_rank: RANK_CEILING,
        max_elements: 100_000,
        max_memory: 256 * 1024 * 1024,
        max_work: 1_000_000,
        max_exact_bits: 1_048_576,
        max_numeric_iterations: 100_000,
        max_depth: DEPTH_CEILING,
    };

    /// Validate the host configuration independently of the program.
    pub fn validate(&self) -> Result<(), Error> {
        let invalid = |message: &str| {
            Diagnostic::new(Category::RuntimeDomain, Span::default(), message).into_error()
        };
        if !(1..=RANK_CEILING).contains(&self.max_rank) {
            return Err(invalid("runtime max_rank must be from 1 through 16"));
        }
        if !(1..=DEPTH_CEILING).contains(&self.max_depth) {
            return Err(invalid("runtime max_depth must be from 1 through 128"));
        }
        let portable = isize::MAX as usize;
        let max_elements = portable / size_of::<super::V>();
        if !(1..=max_elements).contains(&self.max_elements) {
            return Err(invalid(
                "runtime max_elements must be positive and fit a host-sized buffer",
            ));
        }
        if !(1..=portable).contains(&self.max_memory) {
            return Err(invalid(
                "runtime max_memory must be positive and fit in isize",
            ));
        }
        if self.max_work == 0 {
            return Err(invalid("runtime max_work must be positive"));
        }
        if self.max_exact_bits == 0 || self.max_exact_bits as u128 > (portable as u128) * 8 {
            return Err(invalid(
                "runtime max_exact_bits must be positive and fit a host-sized buffer",
            ));
        }
        if self.max_numeric_iterations == 0 {
            return Err(invalid("runtime max_numeric_iterations must be positive"));
        }
        Ok(())
    }
}

impl Default for ResourcePolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Host configuration for the typed runtime. Disabling optimization selects
/// the generic execution path of the same checked HIR.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeOptions {
    pub resources: ResourcePolicy,
    pub optimize: bool,
}

impl RuntimeOptions {
    const DEFAULT: Self = Self {
        resources: ResourcePolicy::DEFAULT,
        optimize: true,
    };

    pub fn validate(&self) -> Result<(), Error> {
        self.resources.validate()
    }
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// An independently configurable ceiling on simultaneously retained lexical
/// frames, including the root. Existing RuntimeOptions literals are unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameLimit(usize);

impl FrameLimit {
    const DEFAULT: Self = Self(100_000);

    pub fn new(limit: usize) -> Result<Self, Error> {
        if !(1..=isize::MAX as usize).contains(&limit) {
            return Err(Diagnostic::new(
                Category::RuntimeDomain,
                Span::default(),
                "runtime max_frames must be positive and fit a host index",
            )
            .into_error());
        }
        Ok(Self(limit))
    }

    pub fn get(self) -> usize {
        self.0
    }

    /// Apply this cap to executions started directly by the closure. Reentrant
    /// execution starts with the default unless its caller explicitly opts in.
    pub fn during<T>(self, run: impl FnOnce() -> T) -> T {
        struct Request(Option<FrameLimit>);
        impl Drop for Request {
            fn drop(&mut self) {
                REQUESTED_FRAME_LIMIT.set(self.0);
            }
        }
        let _request = Request(REQUESTED_FRAME_LIMIT.replace(Some(self)));
        run()
    }
}

impl Default for FrameLimit {
    fn default() -> Self {
        Self::DEFAULT
    }
}

pub(super) fn max_frames() -> usize {
    ACTIVE_FRAME_LIMIT.get().get()
}

/// All execution work consumes the same account: evaluator instructions,
/// native algorithms and committed optimized work. Owned by the run, so a
/// reentrant host callback cannot debit its caller's allowance.
#[derive(Clone)]
pub(in crate::hir_eval) struct WorkBudget(Rc<Cell<usize>>);

pub(in crate::hir_eval) const WORK_LIMIT: &str = "prototype execution limit exhausted";

impl WorkBudget {
    pub(in crate::hir_eval) fn new(limit: usize) -> Self {
        Self(Rc::new(Cell::new(limit)))
    }

    pub(in crate::hir_eval) fn remaining(&self) -> usize {
        self.0.get()
    }

    pub(in crate::hir_eval) fn charge(&self, units: usize) -> super::NumericResult<()> {
        let remaining = self.remaining().checked_sub(units).ok_or(WORK_LIMIT)?;
        self.0.set(remaining);
        Ok(())
    }
}

/// Deterministic UTF-8 work units, independent of allocator width or the
/// host string-comparison implementation. Empty data consumes no byte work.
pub(in crate::hir_eval) fn byte_work(bytes: usize) -> usize {
    bytes.div_ceil(64)
}

pub(in crate::hir_eval) fn active_work_budget() -> Option<WorkBudget> {
    LEDGER.with_borrow(|ledger| ledger.as_ref().map(|ledger| ledger.work.clone()))
}

/// A scalar arithmetic kernel can be reached outside `Eval` (for example
/// through a lift visitor or a native checked algorithm).
pub(in crate::hir_eval) fn charge_native_work(units: usize) -> super::NumericResult<()> {
    LEDGER.with_borrow(|ledger| {
        if let Some(ledger) = ledger {
            ledger.work.charge(units)
        } else {
            Ok(())
        }
    })
}

/// Cumulative bytes admitted at named reservation sites. These buckets
/// do not describe allocator traffic or per-category peak/live memory.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ResourceMemoryBreakdown {
    /// Backing storage for the lexical frame arena, not its binding maps.
    pub frame_arena_bytes: usize,
    /// Instrumented string payload and storage.
    pub text_bytes: usize,
    /// Instrumented wide exact values, not arithmetic scratch space.
    pub wide_exact_bytes: usize,
    /// All remaining tracked reservations, including unclassified sites.
    pub other_bytes: usize,
}

/// Events observed at checked allocation and shared backing boundaries.
/// These are not process allocator or global reference-count totals.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct ResourceAllocationEvents {
    /// Positive-byte admissions by the reservation ledger; not allocations.
    pub reservation_acquires: usize,
    /// Positive-byte lease drops before the completion snapshot.
    pub reservation_releases: usize,
    pub released_bytes: usize,
    /// Positive-byte ownership transfers; not new admissions.
    pub reservation_splits: usize,
    pub reservation_absorbs: usize,
    /// Rc increments for clones and suffixes of already-tracked SharedValues.
    pub tracked_shared_aliases: usize,
}

#[derive(Clone, Copy)]
pub(super) enum ReservationClass {
    Other,
    FrameArena,
    Text,
    WideExact,
}

struct Ledger {
    work: WorkBudget,
    used: Cell<usize>,
    measured: Option<Cell<(usize, usize)>>,
    categories: Option<Cell<ResourceMemoryBreakdown>>,
    allocation_events: Option<Box<Cell<ResourceAllocationEvents>>>,
    cap: usize,
}

impl Ledger {
    fn record_allocation_event(&self, update: impl FnOnce(&mut ResourceAllocationEvents)) {
        if let Some(events) = &self.allocation_events {
            let mut next = events.get();
            update(&mut next);
            events.set(next);
        }
    }
}

thread_local! {
    static OPTIONS: Cell<RuntimeOptions> = const { Cell::new(RuntimeOptions::DEFAULT) };
    static REQUESTED_FRAME_LIMIT: Cell<Option<FrameLimit>> = const { Cell::new(None) };
    static ACTIVE_FRAME_LIMIT: Cell<FrameLimit> = const { Cell::new(FrameLimit::DEFAULT) };
    static PROFILE_ALLOCATIONS: Cell<bool> = const { Cell::new(false) };
    static LEDGER: RefCell<Option<Rc<Ledger>>> = const { RefCell::new(None) };
}

pub(super) fn limits() -> ResourcePolicy {
    OPTIONS.get().resources
}

pub(super) fn optimized() -> bool {
    OPTIONS.get().optimize
}

/// Check a numerical algorithm's bounded iteration work, independently of
/// evaluator fuel and any options passed as Flux values.
pub(super) fn check_iterations(n: usize) -> super::NumericResult<()> {
    if n > limits().max_numeric_iterations {
        return Err("runtime numeric iteration limit exceeded");
    }
    Ok(())
}

pub(super) fn available_memory() -> usize {
    LEDGER.with_borrow(|ledger| {
        ledger
            .as_deref()
            .map_or_else(|| limits().max_memory, |state| state.cap - state.used.get())
    })
}

pub(super) struct Scope {
    ledger: Rc<Ledger>,
    previous_options: RuntimeOptions,
    requested_frame_limit: Option<FrameLimit>,
    previous_frame_limit: FrameLimit,
    previous_ledger: Option<Rc<Ledger>>,
    previous_profile_allocations: bool,
}

impl Scope {
    pub(super) fn work(&self) -> WorkBudget {
        self.ledger.work.clone()
    }

    pub(super) fn tracked_memory(&self) -> (usize, usize) {
        self.ledger.measured.as_ref().map_or((0, 0), Cell::get)
    }

    pub(super) fn tracked_live_bytes(&self) -> usize {
        self.ledger.used.get()
    }

    pub(super) fn allocation_events(&self) -> ResourceAllocationEvents {
        self.ledger
            .allocation_events
            .as_deref()
            .map_or_else(Default::default, Cell::get)
    }

    pub(super) fn reservation_breakdown(&self) -> ResourceMemoryBreakdown {
        self.ledger
            .categories
            .as_ref()
            .map_or_else(Default::default, Cell::get)
    }
}

pub(super) fn enter(options: RuntimeOptions) -> Result<Scope, Error> {
    enter_measured(options, false)
}

pub(super) fn enter_measured(options: RuntimeOptions, track_peak: bool) -> Result<Scope, Error> {
    enter_with_observation(options, track_peak, false)
}

pub(super) fn enter_profiled(options: RuntimeOptions) -> Result<Scope, Error> {
    enter_with_observation(options, true, true)
}

fn enter_with_observation(
    options: RuntimeOptions,
    track_peak: bool,
    track_categories: bool,
) -> Result<Scope, Error> {
    options.validate()?;
    let ledger = Rc::new(Ledger {
        work: WorkBudget::new(options.resources.max_work),
        used: Cell::new(0),
        measured: track_peak.then(|| Cell::new((0, 0))),
        categories: track_categories.then(|| Cell::new(ResourceMemoryBreakdown::default())),
        allocation_events: track_categories
            .then(|| Box::new(Cell::new(ResourceAllocationEvents::default()))),
        cap: options.resources.max_memory,
    });
    let requested_frame_limit = REQUESTED_FRAME_LIMIT.take();
    Ok(Scope {
        previous_options: OPTIONS.replace(options),
        requested_frame_limit,
        previous_frame_limit: ACTIVE_FRAME_LIMIT.replace(requested_frame_limit.unwrap_or_default()),
        previous_ledger: LEDGER.replace(Some(ledger.clone())),
        previous_profile_allocations: PROFILE_ALLOCATIONS.replace(track_categories),
        ledger,
    })
}

pub(super) fn tracked_peak_bytes() -> Option<usize> {
    LEDGER.with_borrow(|ledger| {
        ledger
            .as_ref()?
            .measured
            .as_ref()
            .map(|measured| measured.get().0)
    })
}

impl Drop for Scope {
    fn drop(&mut self) {
        OPTIONS.set(self.previous_options);
        ACTIVE_FRAME_LIMIT.set(self.previous_frame_limit);
        REQUESTED_FRAME_LIMIT.set(self.requested_frame_limit);
        LEDGER.replace(self.previous_ledger.take());
        PROFILE_ALLOCATIONS.set(self.previous_profile_allocations);
    }
}

/// A lease held until a tracked buffer is released. Sharing an allocation
/// shares its one lease too. A nested run cannot release its caller's lease.
pub(super) struct MemoryReservation {
    reservation: Option<(Rc<Ledger>, usize)>,
}

impl Drop for MemoryReservation {
    fn drop(&mut self) {
        if let Some((ledger, bytes)) = &self.reservation {
            ledger.used.set(ledger.used.get() - bytes);
            if *bytes > 0 {
                ledger.record_allocation_event(|events| {
                    events.reservation_releases = events.reservation_releases.saturating_add(1);
                    events.released_bytes = events.released_bytes.saturating_add(*bytes);
                });
            }
        }
    }
}

pub(super) fn reserve(bytes: usize) -> super::NumericResult<MemoryReservation> {
    reserve_classified(bytes, ReservationClass::Other)
}

pub(super) fn reserve_classified(
    bytes: usize,
    class: ReservationClass,
) -> super::NumericResult<MemoryReservation> {
    MemoryReservation::empty().additional_classified(bytes, class)
}

pub(super) fn reserve_for<T>(n: usize) -> super::NumericResult<MemoryReservation> {
    reserve(n.checked_mul(size_of::<T>()).ok_or(TRACKED_MEMORY_LIMIT)?)
}

/// Capacity reservation is acquired before growth and belongs to the backing
/// vector, not the ambient TLS scope at drop time. A truncated arena can reuse
/// its high-water capacity without debiting a second time.
pub(super) struct TrackedVec<T> {
    items: Vec<T>,
    memory: MemoryReservation,
}
impl<T> TrackedVec<T> {
    pub(super) fn new() -> Self {
        Self {
            items: Vec::new(),
            memory: MemoryReservation::empty(),
        }
    }
    pub(super) fn try_with_capacity(capacity: usize) -> super::NumericResult<Self> {
        let memory = reserve_for::<T>(capacity)?;
        let mut items = Vec::new();
        items
            .try_reserve_exact(capacity)
            .map_err(|_| TRACKED_MEMORY_LIMIT)?;
        Ok(Self { items, memory })
    }
    pub(super) fn into_parts(self) -> (Vec<T>, MemoryReservation) {
        (self.items, self.memory)
    }
    pub(super) fn try_push(&mut self, value: T) -> super::NumericResult<()> {
        self.try_push_classified(value, ReservationClass::Other)
    }

    pub(super) fn try_push_classified(
        &mut self,
        value: T,
        class: ReservationClass,
    ) -> super::NumericResult<()> {
        self.try_push_with_ceiling(value, class, usize::MAX)
    }

    pub(super) fn try_push_bounded(
        &mut self,
        value: T,
        ceiling: usize,
    ) -> super::NumericResult<()> {
        self.try_push_with_ceiling(value, ReservationClass::Other, ceiling)
    }

    fn try_push_with_ceiling(
        &mut self,
        value: T,
        class: ReservationClass,
        ceiling: usize,
    ) -> super::NumericResult<()> {
        if self.items.len() >= ceiling {
            return Err(TRACKED_MEMORY_LIMIT);
        }
        if self.items.len() == self.items.capacity() {
            let cap = self.items.capacity();
            let minimum = cap.checked_add(1).ok_or(TRACKED_MEMORY_LIMIT)?;
            let slots_left = self.memory.remaining() / size_of::<T>().max(1);
            let target = cap
                .saturating_mul(2)
                .max(minimum)
                .min(cap.saturating_add(slots_left))
                .min(ceiling);
            if target < minimum {
                return Err(TRACKED_MEMORY_LIMIT);
            }
            let extra = target - cap;
            let bytes = extra
                .checked_mul(size_of::<T>())
                .ok_or(TRACKED_MEMORY_LIMIT)?;
            let incoming = self.memory.additional_classified(bytes, class)?;
            self.items
                .try_reserve_exact(extra)
                .map_err(|_| TRACKED_MEMORY_LIMIT)?;
            self.memory.absorb(incoming);
        }
        self.items.push(value);
        Ok(())
    }
    /// Extend an owned tracked buffer in bulk without overallocating its
    /// reported capacity beyond the caller's physical staging ceiling.
    pub(super) fn try_extend_copy(
        &mut self,
        items: &[T],
        ceiling: usize,
    ) -> super::NumericResult<()>
    where
        T: Copy,
    {
        let needed = self
            .items
            .len()
            .checked_add(items.len())
            .ok_or(TRACKED_MEMORY_LIMIT)?;
        if needed > ceiling {
            return Err(TRACKED_MEMORY_LIMIT);
        }
        let old_capacity = self.items.capacity();
        if needed > old_capacity {
            let slots_left = self.memory.remaining() / size_of::<T>().max(1);
            let capacity = old_capacity
                .saturating_mul(2)
                .min(ceiling)
                .max(needed)
                .min(old_capacity.saturating_add(slots_left));
            if capacity < needed {
                return Err(TRACKED_MEMORY_LIMIT);
            }
            let bytes = (capacity - old_capacity)
                .checked_mul(size_of::<T>())
                .ok_or(TRACKED_MEMORY_LIMIT)?;
            let incoming = self.memory.additional(bytes)?;
            self.items
                .try_reserve_exact(capacity - self.items.len())
                .map_err(|_| TRACKED_MEMORY_LIMIT)?;
            self.memory.absorb(incoming);
        }
        self.items.extend_from_slice(items);
        Ok(())
    }
    pub(super) fn pop(&mut self) -> Option<T> {
        self.items.pop()
    }
    pub(super) fn truncate(&mut self, len: usize) {
        self.items.truncate(len);
    }
}
impl<T> std::ops::Deref for TrackedVec<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items
    }
}
impl<T> std::ops::DerefMut for TrackedVec<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.items
    }
}

impl MemoryReservation {
    pub(super) fn grow(&mut self, bytes: usize) -> super::NumericResult<()> {
        self.absorb(self.additional(bytes)?);
        Ok(())
    }

    fn empty() -> Self {
        Self {
            reservation: LEDGER.with_borrow(|s| s.as_ref().map(|ledger| (Rc::clone(ledger), 0))),
        }
    }
    fn remaining(&self) -> usize {
        self.reservation.as_ref().map_or_else(
            || limits().max_memory,
            |(ledger, _)| ledger.cap - ledger.used.get(),
        )
    }
    fn additional(&self, bytes: usize) -> super::NumericResult<Self> {
        self.additional_classified(bytes, ReservationClass::Other)
    }

    fn additional_classified(
        &self,
        bytes: usize,
        class: ReservationClass,
    ) -> super::NumericResult<Self> {
        if bytes > self.remaining() {
            return Err(TRACKED_MEMORY_LIMIT);
        }
        let reservation = self.reservation.as_ref().map(|(ledger, _)| {
            let used = ledger.used.get() + bytes;
            ledger.used.set(used);
            if let Some(measured) = &ledger.measured {
                let (peak, total) = measured.get();
                measured.set((peak.max(used), total.saturating_add(bytes)));
            }
            if bytes > 0 {
                ledger.record_allocation_event(|events| {
                    events.reservation_acquires = events.reservation_acquires.saturating_add(1);
                });
            }
            if let Some(categories) = &ledger.categories {
                let mut counts = categories.get();
                let bucket = match class {
                    ReservationClass::Other => &mut counts.other_bytes,
                    ReservationClass::FrameArena => &mut counts.frame_arena_bytes,
                    ReservationClass::Text => &mut counts.text_bytes,
                    ReservationClass::WideExact => &mut counts.wide_exact_bytes,
                };
                *bucket = bucket.saturating_add(bytes);
                categories.set(counts);
            }
            (Rc::clone(ledger), bytes)
        });
        Ok(Self { reservation })
    }
    fn absorb(&mut self, mut other: Self) {
        if let (Some((a, bytes)), Some((b, extra))) =
            (&mut self.reservation, other.reservation.take())
        {
            debug_assert!(Rc::ptr_eq(a, &b));
            *bytes += extra;
            if extra > 0 {
                a.record_allocation_event(|events| {
                    events.reservation_absorbs = events.reservation_absorbs.saturating_add(1);
                });
            }
        }
    }
    fn record_shared_alias(&self) {
        if let Some((ledger, bytes)) = &self.reservation {
            if *bytes > 0 {
                ledger.record_allocation_event(|events| {
                    events.tracked_shared_aliases = events.tracked_shared_aliases.saturating_add(1);
                });
            }
        }
    }

    /// Transfer ownership of part of an already admitted allocation budget.
    /// The live and cumulative counters do not change during the transfer.
    pub(super) fn split_for<T>(&mut self, count: usize) -> super::NumericResult<Self> {
        let need = count
            .checked_mul(size_of::<T>())
            .ok_or(TRACKED_MEMORY_LIMIT)?;
        let Some((ledger, bytes)) = &mut self.reservation else {
            return Ok(Self { reservation: None });
        };
        *bytes = bytes.checked_sub(need).ok_or(TRACKED_MEMORY_LIMIT)?;
        if need > 0 {
            ledger.record_allocation_event(|events| {
                events.reservation_splits = events.reservation_splits.saturating_add(1);
            });
        }
        Ok(Self {
            reservation: Some((Rc::clone(ledger), need)),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_and_evaluator_work_share_one_reentrant_budget() {
        let options = RuntimeOptions {
            resources: ResourcePolicy {
                max_work: 12,
                ..Default::default()
            },
            ..Default::default()
        };
        let outer = enter(options).unwrap();
        let fuel = outer.work();
        fuel.charge(2).unwrap();
        charge_native_work(3).unwrap();
        assert_eq!(fuel.remaining(), 7);
        {
            let inner = enter(options).unwrap();
            charge_native_work(12).unwrap();
            assert_eq!(inner.work().remaining(), 0);
            assert_eq!(charge_native_work(1), Err(WORK_LIMIT));
            assert_eq!(fuel.remaining(), 7);
        }
        charge_native_work(7).unwrap();
        assert_eq!(fuel.remaining(), 0);
        assert_eq!(fuel.charge(1), Err(WORK_LIMIT));
    }

    #[test]
    fn scoped_frame_cap_is_applied_to_each_direct_run_not_reentrant_runs() {
        assert!(FrameLimit::new(0).is_err());
        let cap = FrameLimit::new(12).unwrap();
        cap.during(|| {
            for _ in 0..2 {
                let outer = enter(RuntimeOptions::default()).unwrap();
                assert_eq!(max_frames(), 12);
                {
                    let _inner = enter(RuntimeOptions::default()).unwrap();
                    assert_eq!(max_frames(), FrameLimit::default().get());
                }
                assert_eq!(max_frames(), 12);
                FrameLimit::new(5).unwrap().during(|| {
                    let _inner = enter(RuntimeOptions::default()).unwrap();
                    assert_eq!(max_frames(), 5);
                });
                assert_eq!(max_frames(), 12);
                drop(outer);
            }
        });
        let _next = enter(RuntimeOptions::default()).unwrap();
        assert_eq!(max_frames(), FrameLimit::default().get());
    }

    #[test]
    fn profiling_tracks_peak_live_leases_inside_its_own_scope_only() {
        let outer = enter_measured(RuntimeOptions::default(), true).unwrap();
        assert_eq!(tracked_peak_bytes(), Some(0));
        let first = reserve(24).unwrap();
        let second = reserve(16).unwrap();
        assert_eq!(tracked_peak_bytes(), Some(40));
        drop(second);
        {
            let _inner = enter(RuntimeOptions::default()).unwrap();
            let _scratch = reserve(256).unwrap();
            assert_eq!(tracked_peak_bytes(), None);
            assert_eq!(outer.tracked_memory(), (40, 40));
        }
        assert_eq!(tracked_peak_bytes(), Some(40));
        drop(first);
        assert_eq!(tracked_peak_bytes(), Some(40));
    }

    #[test]
    fn profiling_counts_positive_lease_ownership_events_without_double_charging() {
        let scope = enter_profiled(RuntimeOptions::default()).unwrap();
        let zero = reserve(0).unwrap();
        let mut initial = reserve(32).unwrap();
        let split = initial.split_for::<u64>(1).unwrap();
        initial.absorb(reserve(16).unwrap());
        assert_eq!(scope.tracked_memory(), (48, 48));
        // Leases remain owned by the admitting ledger when moved into or
        // dropped in an unrelated execution.
        {
            let inner = enter_profiled(RuntimeOptions::default()).unwrap();
            drop(split);
            let tmp = reserve(16).unwrap();
            assert_eq!(inner.allocation_events().reservation_acquires, 1);
            drop(tmp);
            assert_eq!(inner.allocation_events().released_bytes, 16);
        }
        assert_eq!(scope.tracked_live_bytes(), 40);
        assert_eq!(
            scope.allocation_events(),
            ResourceAllocationEvents {
                reservation_acquires: 2,
                reservation_releases: 1,
                released_bytes: 8,
                reservation_splits: 1,
                reservation_absorbs: 1,
                tracked_shared_aliases: 0,
            },
        );
        drop((zero, initial));
        assert_eq!(scope.tracked_live_bytes(), 0);
        assert_eq!(scope.allocation_events().reservation_releases, 2);
        assert_eq!(scope.allocation_events().released_bytes, 48);
    }

    #[test]
    fn nested_runs_restore_options_and_isolate_live_allocations() {
        let options = RuntimeOptions {
            resources: ResourcePolicy {
                max_memory: 8,
                ..Default::default()
            },
            optimize: false,
        };
        let _outer = enter(options).unwrap();
        assert!(!optimized());
        let reserved = reserve_for::<u64>(1).unwrap();
        assert_eq!(available_memory(), 0);
        assert!(reserve(1).is_err());
        {
            let _inner = enter(RuntimeOptions::default()).unwrap();
            assert!(optimized());
            let _temporary = reserve(16).unwrap();
            assert_eq!(available_memory(), limits().max_memory - 16);
        }
        assert!(!optimized());
        assert_eq!(available_memory(), 0);
        drop(reserved);
        assert_eq!(available_memory(), 8);
    }

    #[test]
    fn zero_and_unsupported_configuration_are_invalid() {
        for policy in [
            ResourcePolicy {
                max_rank: 0,
                ..Default::default()
            },
            ResourcePolicy {
                max_rank: RANK_CEILING + 1,
                ..Default::default()
            },
            ResourcePolicy {
                max_elements: 0,
                ..Default::default()
            },
            ResourcePolicy {
                max_memory: 0,
                ..Default::default()
            },
            ResourcePolicy {
                max_work: 0,
                ..Default::default()
            },
            ResourcePolicy {
                max_exact_bits: 0,
                ..Default::default()
            },
            ResourcePolicy {
                max_numeric_iterations: 0,
                ..Default::default()
            },
            ResourcePolicy {
                max_depth: DEPTH_CEILING + 1,
                ..Default::default()
            },
        ] {
            assert!(policy.validate().is_err());
        }
    }

    #[test]
    fn generated_and_wrapped_values_obey_configured_exact_caps() {
        for (bits, source) in [
            (
                4,
                r#"<< dt
date := dt.days "2026-11-28""#,
            ),
            (
                4,
                r#"<< arr
id(x:z):z := x
order := arr.grade &id [1z 1z 1z 1z 1z 1z 1z 1z 1z 1z 1z 1z 1z 1z 1z 1z]"#,
            ),
            (
                2,
                r#"a := #* [3n] [1z 2z 3z]
hold(x,y:z):z := x
scan := \: &hold 0z a
dims := @ &#. scan"#,
            ),
        ] {
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    resources: ResourcePolicy {
                        max_exact_bits: bits,
                        ..Default::default()
                    },
                    optimize,
                };
                let error = crate::run_source_with_options(source, options).unwrap_err();
                assert!(
                    error.message.contains("resource bit limit"),
                    "{source}: {error}"
                );
            }
        }
    }
}
