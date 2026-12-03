use super::*;
use crate::hir_eval::resources::{
    available_memory, enter_measured, ResourcePolicy, RuntimeOptions,
};

const AT: Span = Span { start: 1, end: 5 };
const KEY_AT: Span = Span { start: 2, end: 3 };

fn ok<T>(result: R<T>) -> T {
    result.unwrap_or_else(|why| panic!("{}", why.into_error()))
}

fn assert_error<T>(result: R<T>, text: &str, at: Span) {
    let error = result
        .err()
        .expect("builder accepted bad stage")
        .into_error();
    assert!(error.message.contains(text), "{error}");
    assert_eq!(error.structured().unwrap().primary, at);
}

#[test]
fn staged_dictionary_preserves_order_and_transfers_only_the_output_lease() {
    let _ledger = enter_measured(RuntimeOptions::default(), true).unwrap();
    let initial = available_memory();
    let mut builder = ok(DictionaryBuilder::begin(2, AT));
    for (key, value) in [(true, false), (false, true)] {
        ok(
            builder.accept_key_with_meter(V::Bool(key), KEY_AT, |units, at| {
                assert_eq!((units, at), (canonical_key_work(0), KEY_AT));
                Ok(())
            }),
        );
        ok(builder.accept_value(V::Bool(value)));
    }
    let V::Dict(values) = ok(builder.finish()) else {
        panic!("expected dictionary");
    };
    assert!(matches!(
        &*values,
        [
            (V::Bool(true), V::Bool(false)),
            (V::Bool(false), V::Bool(true))
        ]
    ));
    assert_eq!(available_memory(), initial - 2 * size_of::<(V, V)>());
    drop(values);
    assert_eq!(available_memory(), initial);
}

#[test]
fn dictionary_stages_reject_missing_duplicate_and_unfinished_pairs() {
    let _ledger = enter_measured(RuntimeOptions::default(), true).unwrap();
    let initial = available_memory();
    let mut builder = ok(DictionaryBuilder::begin(2, AT));
    assert_error(builder.accept_value(V::Unit), "no admitted key", AT);
    ok(builder.accept_key_with_meter(V::Bool(true), KEY_AT, |_, _| Ok(())));
    assert_error(
        builder.accept_key_with_meter(V::Bool(false), KEY_AT, |_, _| {
            panic!("a second key must not be admitted before its value");
        }),
        "unexpected checked dictionary key",
        KEY_AT,
    );
    ok(builder.accept_value(V::Unit));
    assert_error(
        builder.accept_key_with_meter(V::Bool(true), KEY_AT, |_, at| {
            Err(error(at, "work refused"))
        }),
        "work refused",
        KEY_AT,
    );
    assert_error(
        builder.accept_key_with_meter(V::Bool(true), KEY_AT, |_, _| Ok(())),
        "duplicate dictionary key",
        KEY_AT,
    );
    assert_error(builder.finish(), "incomplete checked dictionary", AT);
    assert_eq!(available_memory(), initial);
}

#[test]
fn dropping_partial_dictionary_releases_pending_key_and_preflight() {
    let _ledger = enter_measured(RuntimeOptions::default(), true).unwrap();
    let initial = available_memory();
    let mut builder = ok(DictionaryBuilder::begin(1, AT));
    ok(builder.accept_key_with_meter(V::Bool(false), KEY_AT, |_, _| Ok(())));
    assert!(available_memory() < initial);
    drop(builder);
    assert_eq!(available_memory(), initial);
}

#[test]
fn reference_dictionary_preflights_and_checks_a_duplicate_before_its_value() {
    for optimize in [false, true] {
        let source = "d := #{ 1.00d : .{b := 7q, a := 6q}, 1d : .{b := (/ 1q 0q), a := 0q} }";
        let opts = |max_elements| RuntimeOptions {
            optimize,
            resources: ResourcePolicy {
                max_elements,
                ..ResourcePolicy::default()
            },
        };
        let err = crate::run_source_with_options(source, opts(1)).unwrap_err();
        assert!(err.message.contains("dictionary exceeds"), "{err}");
        let err = crate::run_source_with_options(source, opts(2)).unwrap_err();
        assert!(err.message.contains("duplicate dictionary key"), "{err}");
        let span = err.structured().unwrap().primary;
        assert_eq!(&source[span.start..span.end], "1d");
    }
}
