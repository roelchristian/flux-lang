use super::*;
use crate::{
    hir_eval::value::Record,
    parser::parse,
    semantic::{prepare, Mode},
    FsInput, RuntimeOptions,
};
use std::io;

fn options(max_work: usize, optimize: bool) -> RuntimeOptions {
    let mut options = RuntimeOptions::default();
    options.resources.max_work = max_work;
    options.optimize = optimize;
    options
}

fn payload(last: char) -> V {
    // 64 two-byte UTF-8 characters plus one ASCII byte.
    V::String(Text::adopt(format!("{}{last}", "é".repeat(64))).unwrap())
}

#[test]
fn pondus_record_key_walk_spends_only_completed_checkpoints() {
    let key = |last| V::Record(Record::from(vec![("code".into(), payload(last))]));
    let left = V::Dict([(key('x'), V::Bool(true))].into());
    let same = V::Dict([(key('x'), V::Bool(true))].into());
    let absent = V::Dict([(key('y'), V::Bool(false))].into());

    // Root is free. A candidate probe costs 1, an equal four-byte label 2,
    // and a visited 129-byte payload 4. A matching key reaches a final
    // one-unit value visit; a missing key never reaches it.
    for optimize in [false, true] {
        for (right, found) in [(&same, true), (&absent, false)] {
            let total = if found { 8 } else { 7 };
            for cap in 1..=10 {
                let scope = resources::enter(options(cap, optimize)).unwrap();
                let result = equal_metered(&left, right);
                let spent = match cap {
                    1..=2 => 1,
                    3..=6 => 3,
                    _ => cap.min(total),
                };
                assert_eq!(scope.work().remaining(), cap - spent);
                assert_eq!(
                    result,
                    if cap < total {
                        Err(resources::WORK_LIMIT)
                    } else {
                        Ok(found)
                    },
                    "optimize={optimize}, found={found}, cap={cap}"
                );
            }
        }
    }
}

#[test]
fn pondus_comparison_budget_has_one_owner_across_nested_scopes() {
    let outer = resources::enter(options(11, false)).unwrap();
    let owner = outer.work();
    let retained = CompareMeter::new();
    retained.charge(3).unwrap();
    resources::charge_native_work(2).unwrap();
    assert_eq!(owner.remaining(), 6);

    {
        let nested = resources::enter(options(5, true)).unwrap();
        let child = nested.work();
        // Actual native equality inside the nested run spends its allowance.
        assert_eq!(equal_metered(&payload('x'), &payload('y')), Ok(false));
        assert_eq!(child.remaining(), 2);
        assert_eq!(resources::charge_native_work(3), Err(resources::WORK_LIMIT));
        assert_eq!(child.remaining(), 2);

        // A captured budget alias does not look up the now-current run or use
        // the balance that was available when its meter was constructed.
        // This checks ownership only; the callback-free walker does not pause
        // its cooperative cancellation state or execute a nested Flux run.
        assert_eq!(retained.charge(7), Err(resources::WORK_LIMIT));
        assert_eq!(owner.remaining(), 6);
        retained.charge(4).unwrap();
        assert_eq!(owner.remaining(), 2);
        assert_eq!(child.remaining(), 2);
    }

    resources::charge_native_work(2).unwrap();
    assert_eq!(owner.remaining(), 0);
    assert_eq!(retained.charge(1), Err(resources::WORK_LIMIT));
    assert_eq!(owner.remaining(), 0);
}

#[cfg(panic = "unwind")]
#[test]
fn pondus_budget_scope_restores_owner_after_unwind_not_stale_credit() {
    let outer = resources::enter(options(5, false)).unwrap();
    let meter = CompareMeter::new();
    meter.charge(2).unwrap();
    let unwound = std::panic::catch_unwind(|| {
        let inner = resources::enter(options(2, false)).unwrap();
        assert_eq!(
            equal_metered(&payload('a'), &payload('b')),
            Err(resources::WORK_LIMIT)
        );
        assert_eq!(inner.work().remaining(), 2);
        resources::charge_native_work(2).unwrap();
        std::panic::resume_unwind(Box::new("synthetic cleanup challenge"));
    });
    assert_eq!(
        unwound.unwrap_err().downcast_ref::<&str>(),
        Some(&"synthetic cleanup challenge"),
    );
    assert_eq!(outer.work().remaining(), 3);
    resources::charge_native_work(2).unwrap();
    assert_eq!(meter.charge(2), Err(resources::WORK_LIMIT));
    assert_eq!(outer.work().remaining(), 1);
}

#[test]
fn pondus_authored_structural_equality_preserves_work_and_first_failure() {
    let word = format!("{}x", "é".repeat(64));
    let mismatch = format!("{}y", "é".repeat(64));
    let source = format!(
        "a := #{{ .{{ code := \"{word}\" }} : 7z }}\n\
         b := #{{ .{{ code := \"{word}\" }} : 7z }}\n\
         c := #{{ .{{ code := \"{mismatch}\" }} : 8z }}\n\
         !^ =>\n    ! print \"before\"\n    ! print (== a b, == a c)\n"
    );
    let parsed = parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let sample = |cap, optimize| {
        let mut out = Vec::new();
        let run = prepared.run_with_host_resource_metrics(
            &mut FsInput,
            &mut io::empty(),
            &[],
            &mut out,
            options(cap, optimize),
        );
        let observed = run
            .map(|(result, metrics)| (result.status, metrics.work_units))
            .map_err(|error| {
                (
                    error.start,
                    error.structured().unwrap().primary.end,
                    error.message,
                )
            });
        (observed, out)
    };

    let (ok, out) = sample(RuntimeOptions::default().resources.max_work, false);
    let (status, work) = ok.unwrap();
    assert_eq!(status, 0);
    assert_eq!(out, b"before\n(1b, 0b)\n");
    assert_eq!(
        sample(RuntimeOptions::default().resources.max_work, true),
        (Ok((0, work)), out)
    );

    let mut compare_failures = 0;
    for cap in 1..=work + 1 {
        let ordinary = sample(cap, false);
        let optimized = sample(cap, true);
        assert_eq!(ordinary, optimized, "work budget {cap}");
        if let Err((start, _, message)) = &ordinary.0 {
            assert_eq!(message, &format!("R0001: {}", resources::WORK_LIMIT));
            if source[*start..].starts_with("== a ") {
                compare_failures += 1;
                assert_eq!(ordinary.1, b"before\n");
            }
        }
    }
    assert!(compare_failures > 0, "no comparison work cutoff observed");
}
