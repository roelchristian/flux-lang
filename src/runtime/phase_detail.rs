//! Opt-in timing of one execution. A nested execution replaces (and restores)
//! its caller's observer, even when the nested run is not being measured.
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct RuntimePhaseDetail {
    pub executable_lowering: Duration,
    pub executable_verification: Duration,
    /// Admission not attributed to lowering or verification, including image
    /// and ownership preparation. The parent is absent on the HIR route.
    pub executable_preparation: Duration,
    pub executable_lowering_attempts: usize,
    pub executable_verification_attempts: usize,
    pub executable_cache_hits: usize,
    pub executable_cache_misses: usize,
    /// Plan entries still retained by the currently admitted lexical generation.
    pub retained_executable_plans: usize,
    pub startup_render: Duration,
    pub startup_host_io: Duration,
    pub root_render: Duration,
    pub root_host_io: Duration,
    pub runtime_settlement: Duration,
}

#[derive(Clone, Copy, Default)]
pub(super) enum Stage {
    #[default]
    Admission,
    Startup,
    Root,
    Settlement,
}

#[derive(Clone, Copy)]
enum Segment {
    Lowering,
    Verification,
    Render,
    HostIo,
}

#[derive(Default)]
struct Active {
    measurement: RuntimePhaseDetail,
    stage: Stage,
    timing_segment: bool,
}

thread_local! {
    static ACTIVE: RefCell<Option<Box<Active>>> = const { RefCell::new(None) };
}

pub(super) struct Scope {
    previous: Option<Box<Active>>,
    enabled: bool,
}

impl Scope {
    pub(super) fn enter(enabled: bool) -> Self {
        Self {
            previous: ACTIVE.with(|active| active.replace(enabled.then(Box::<Active>::default))),
            enabled,
        }
    }

    pub(super) fn stage(&self, stage: Stage) {
        if !self.enabled {
            return;
        }
        ACTIVE.with(|active| {
            if let Some(run) = active.borrow_mut().as_mut() {
                debug_assert!(!run.timing_segment);
                run.stage = stage;
            }
        });
    }

    pub(super) fn detail(&self) -> Option<RuntimePhaseDetail> {
        if !self.enabled {
            return None;
        }
        ACTIVE.with(|active| active.borrow().as_ref().map(|run| run.measurement))
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        drop(ACTIVE.with(|active| active.replace(self.previous.take())));
    }
}

struct Timer {
    segment: Segment,
    stage: Stage,
    start: Instant,
}

impl Timer {
    #[inline]
    fn enter(segment: Segment) -> Option<Self> {
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            let run = active.as_mut()?;
            if run.timing_segment {
                return None;
            }
            match (segment, run.stage) {
                (Segment::Lowering, Stage::Admission) => {
                    run.measurement.executable_lowering_attempts += 1;
                }
                (Segment::Verification, Stage::Admission) => {
                    run.measurement.executable_verification_attempts += 1;
                }
                (Segment::Render | Segment::HostIo, Stage::Startup | Stage::Root) => {}
                _ => return None,
            }
            run.timing_segment = true;
            Some(Self {
                segment,
                stage: run.stage,
                start: Instant::now(),
            })
        })
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        let elapsed = self.start.elapsed();
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            // Nested run guards have restored this exact observation before
            // returning or unwinding through the measured boundary.
            let run = active.as_mut().expect("phase timer has an active observer");
            run.timing_segment = false;
            let detail = &mut run.measurement;
            let target = match (self.segment, self.stage) {
                (Segment::Lowering, Stage::Admission) => &mut detail.executable_lowering,
                (Segment::Verification, Stage::Admission) => &mut detail.executable_verification,
                (Segment::Render, Stage::Startup) => &mut detail.startup_render,
                (Segment::HostIo, Stage::Startup) => &mut detail.startup_host_io,
                (Segment::Render, Stage::Root) => &mut detail.root_render,
                (Segment::HostIo, Stage::Root) => &mut detail.root_host_io,
                _ => unreachable!("only admitted timing segments"),
            };
            *target += elapsed;
        });
    }
}

#[inline]
pub(crate) fn lowering<T>(run: impl FnOnce() -> T) -> T {
    let _timer = Timer::enter(Segment::Lowering);
    run()
}

#[inline]
pub(crate) fn verification<T>(run: impl FnOnce() -> T) -> T {
    let _timer = Timer::enter(Segment::Verification);
    run()
}

#[inline]
pub(super) fn render<T>(run: impl FnOnce() -> T) -> T {
    let _timer = Timer::enter(Segment::Render);
    run()
}

#[inline]
pub(crate) fn host_io<T>(run: impl FnOnce() -> T) -> T {
    let _timer = Timer::enter(Segment::HostIo);
    run()
}

#[inline]
pub(super) fn cache(hit: bool) {
    ACTIVE.with(|active| {
        if let Some(run) = active.borrow_mut().as_mut() {
            if matches!(run.stage, Stage::Admission) {
                if hit {
                    run.measurement.executable_cache_hits += 1;
                } else {
                    run.measurement.executable_cache_misses += 1;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_detail_isolates_both_nested_execution_modes_and_recovers_from_unwind() {
        let outer = Scope::enter(true);
        lowering(|| {
            // Other observers, or the disabled scope for an ordinary nested
            // run, cannot overwrite this timer's active segment.
            let unobserved = Scope::enter(false);
            lowering(|| ());
            assert!(unobserved.detail().is_none());
            drop(unobserved);

            let _ = std::panic::catch_unwind(|| {
                let nested = Scope::enter(true);
                lowering(|| ());
                verification(|| ());
                assert_eq!(nested.detail().unwrap().executable_verification_attempts, 1);
                panic!("nested execution test unwind");
            });
        });
        let observed = outer.detail().unwrap();
        assert_eq!(observed.executable_lowering_attempts, 1);
        assert_eq!(observed.executable_verification_attempts, 0);
    }
}
