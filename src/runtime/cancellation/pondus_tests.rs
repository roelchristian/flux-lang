use super::*;
use crate::{
    hir_eval::{resources, value::equal_metered, V},
    RuntimeOptions,
};

struct CancelAt(Option<usize>);

impl CancelAt {
    fn install(poll_index: usize) -> Self {
        Self(CANCEL_IN_POLLS.replace(Some(poll_index)))
    }
}

impl Drop for CancelAt {
    fn drop(&mut self) {
        CANCEL_IN_POLLS.set(self.0);
    }
}

#[test]
fn pondus_structural_comparison_polls_at_original_charge_boundaries() {
    let values = V::Sequence(vec![V::Bool(true); 257].into());
    for optimize in [false, true] {
        // Step 1 is the zero-cost root. Step 257 is child 256, after
        // exactly 255 one-unit child visits. A rejected debit cannot
        // consume any work, and cannot delay a cancellation at that step.
        for (cap, poll, expected, remaining, cancelled) in [
            (1, 0, Err(CANCELLED), 1, true),
            (254, 1, Err(resources::WORK_LIMIT), 0, false),
            (255, 1, Err(CANCELLED), 0, true),
            (256, 1, Err(CANCELLED), 1, true),
            (257, 2, Ok(true), 0, false),
        ] {
            let mut options = RuntimeOptions::default();
            options.resources.max_work = cap;
            options.optimize = optimize;
            let work = resources::enter(options).unwrap();
            let token = CancellationToken::new();
            let _control = Scope::enter(Some(&token));
            let _arm = CancelAt::install(poll);
            assert_eq!(
                equal_metered(&values, &values),
                expected,
                "optimize={optimize}, cap={cap}, poll={poll}"
            );
            assert_eq!(token.is_cancelled(), cancelled);
            assert_eq!(work.work().remaining(), remaining);
        }
    }
}
