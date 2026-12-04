//! Public Spectrum checks against analytic values and the original stencil.
//! Repeated eigenspaces are compared by projector, never by individual column.

use super::script::Script;
use crate::support::configure_execution;
use std::process::Output;

fn across_routes(source: &str, limits: &[(&str, &str)], inspect: impl Fn(&str, Output)) {
    let script = Script::canonical("flux-spectrum", "spectrum.flx", source);
    script.check_hir();
    for (mode, registrum) in [(Some("run-hir"), false), (None, false), (None, true)] {
        for generic in [false, true] {
            let arm = format!("{mode:?}, registrum={registrum}, generic={generic}");
            let mut command = script.command(mode);
            configure_execution(&mut command, generic, limits);
            command.env("FLUX_REGISTRUM", if registrum { "1" } else { "0" });
            inspect(&arm, command.output().expect("invoke Flux Spectrum"));
        }
    }
}

fn stdout(arm: &str, result: Output) -> String {
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{arm}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn numbers<T: std::str::FromStr>(text: &str) -> Vec<T> {
    text.strip_prefix('[')
        .and_then(|text| text.strip_suffix(']'))
        .unwrap_or_else(|| panic!("expected a rendered sequence: {text:?}"))
        .split_whitespace()
        .map(|value| {
            value
                .parse()
                .unwrap_or_else(|_| panic!("invalid numeric literal {value:?}"))
        })
        .collect()
}

fn close(actual: f64, expected: f64, allowed: f64, arm: &str) {
    assert!(
        actual.is_finite() && (actual - expected).abs() <= allowed,
        "{arm}: actual {actual:e}, expected {expected:e}, tolerance {allowed:e}"
    );
}

fn verify(
    values: &[f64],
    vectors: &[f64],
    expected: &[f64],
    n: usize,
    scale: f64,
    multiply: impl Fn(&[f64]) -> Vec<f64>,
    arm: &str,
) {
    let k = expected.len();
    assert_eq!(values.len(), k, "{arm}");
    assert_eq!(vectors.len(), n * k, "{arm}");
    assert!(values.windows(2).all(|v| v[0] <= v[1]), "{arm}");
    for (&actual, &expected) in values.iter().zip(expected) {
        close(actual, expected, 3e-10 * scale, arm);
    }
    let columns = (0..k)
        .map(|j| vectors[j..].iter().step_by(k).copied().collect::<Vec<_>>())
        .collect::<Vec<_>>();
    for (i, column) in columns.iter().enumerate() {
        let applied = multiply(column);
        assert_eq!(applied.len(), n, "{arm}");
        let scaled_norm = applied
            .iter()
            .zip(column)
            .map(|(av, value)| ((av - values[i] * value) / scale).powi(2))
            .sum::<f64>()
            .sqrt();
        close(scaled_norm, 0.0, 2e-10, arm);
        for (j, other) in columns.iter().enumerate() {
            let dot = column.iter().zip(other).map(|(a, b)| a * b).sum::<f64>();
            close(dot, f64::from(i == j), 2e-9, arm);
        }
    }
}

#[test]
fn analytic_toeplitz_agrees_with_full_and_contiguous_selected_pairs() {
    const SOURCE: &str = r#"
<< lin
toeplitz := form [5n 5n] [
    2r -1r  0r  0r  0r
   -1r  2r -1r  0r  0r
    0r -1r  2r -1r  0r
    0r  0r -1r  2r -1r
    0r  0r  0r -1r  2r
]
missing:?.{values:array[r], vectors:array[r]} := ?0
no_values:?array[r] := ?0
full := ^= lin.eigh toeplitz =>
    _ : ?! missing
selected := ^= lin.eigh_range 2n 4n toeplitz =>
    _ : ?! missing
selected_values := ^= lin.eigvalsh_range 2n 4n toeplitz =>
    _ : ?! no_values
all_values := ^= lin.eigvalsh toeplitz =>
    _ : ?! no_values
single := ^= lin.eigh_range 5n 5n toeplitz =>
    _ : ?! missing
!^ =>
    ! print dim .values full
    ! print dim .vectors full
    ! print (,. .values full)
    ! print (,. .vectors full)
    ! print dim .values selected
    ! print dim .vectors selected
    ! print (,. .values selected)
    ! print (,. .vectors selected)
    ! print (,. selected_values)
    ! print (,. all_values)
    ! print dim .vectors single
    ! print (,. .values single)
    ! print (,. .vectors single)
"#;
    let expected = (1..=5)
        .map(|r| 2.0 - 2.0 * (f64::from(r) * std::f64::consts::PI / 6.0).cos())
        .collect::<Vec<_>>();
    let multiply = |v: &[f64]| {
        (0usize..5)
            .map(|i| {
                2.0 * v[i] - v.get(i.wrapping_sub(1)).unwrap_or(&0.0) - v.get(i + 1).unwrap_or(&0.0)
            })
            .collect::<Vec<_>>()
    };
    across_routes(SOURCE, &[], |arm, result| {
        let output = stdout(arm, result);
        let lines = output.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 13, "{arm}: {output}");
        assert_eq!(
            (lines[0], lines[1], lines[4], lines[5], lines[10]),
            ("[5]", "[5 5]", "[3]", "[5 3]", "[5 1]"),
            "{arm}"
        );
        verify(
            &numbers(lines[2]),
            &numbers(lines[3]),
            &expected,
            5,
            4.0,
            multiply,
            arm,
        );
        verify(
            &numbers(lines[6]),
            &numbers(lines[7]),
            &expected[1..4],
            5,
            4.0,
            multiply,
            arm,
        );
        for (row, values) in [(8, &expected[1..4]), (9, &expected[..])] {
            let actual: Vec<f64> = numbers(lines[row]);
            assert_eq!(actual.len(), values.len(), "{arm}");
            for (&a, &e) in actual.iter().zip(values) {
                close(a, e, 3e-10, arm);
            }
        }
        verify(
            &numbers(lines[11]),
            &numbers(lines[12]),
            &expected[4..],
            5,
            4.0,
            multiply,
            arm,
        );
    });
}

#[test]
fn repeated_eigenvalues_preserve_the_subspace_instead_of_a_column_spelling() {
    // 2I + 11ᵀ: the repeated eigenvalue 2 has projector I - 11ᵀ/3.
    const SOURCE: &str = r#"
<< lin
a := form [3n 3n] [3r 1r 1r 1r 3r 1r 1r 1r 3r]
missing:?.{values:array[r], vectors:array[r]} := ?0
full := ^= lin.eigh a =>
    _ : ?! missing
selected := ^= lin.eigh_range 1n 2n a =>
    _ : ?! missing
crossing := ^= lin.eigh_range 2n 3n a =>
    _ : ?! missing
!^ =>
    ! print (,. .values full)
    ! print (,. .vectors full)
    ! print (,. .values selected)
    ! print (,. .vectors selected)
    ! print (,. .values crossing)
    ! print (,. .vectors crossing)
"#;
    let multiply = |v: &[f64]| {
        v.iter()
            .map(|cell| 2.0 * cell + v.iter().sum::<f64>())
            .collect()
    };
    across_routes(SOURCE, &[], |arm, result| {
        let output = stdout(arm, result);
        let lines = output.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 6, "{arm}");
        for (start, expected) in [
            (0, &[2.0, 2.0, 5.0][..]),
            (2, &[2.0, 2.0]),
            (4, &[2.0, 5.0]),
        ] {
            let values = numbers(lines[start]);
            let vectors = numbers(lines[start + 1]);
            verify(&values, &vectors, expected, 3, 5.0, multiply, arm);
            if start == 4 {
                // A slice through a repeated cluster need not choose the exact
                // same direction as a full solve, but must remain invariant.
                continue;
            }
            let stride = expected.len();
            for i in 0..3 {
                for j in 0..3 {
                    let projector = (0..2)
                        .map(|column| vectors[i * stride + column] * vectors[j * stride + column])
                        .sum::<f64>();
                    close(projector, f64::from(i == j) - 1.0 / 3.0, 2e-9, arm);
                }
            }
        }
    });
}

#[test]
fn coupled_hamiltonian_checks_discrete_spectrum_and_the_original_stencil() {
    // Independent standard-library Jacobi reference:
    // python3 -B tests/oracles/spectrum_oracle.py --reference-only
    let expected = [
        0.989_075_006_927,
        1.171_645_852_980,
        1.618_489_530_980,
        1.800_974_953_870,
        3.654_283_713_790,
        3.654_435_888_090,
    ];
    const GRID: usize = 6;
    let h = 12.0 / 7.0;
    let edge = -0.5 / (h * h);
    let multiply = |v: &[f64]| {
        (0..GRID * GRID)
            .map(|index| {
                let (i, j) = (index / GRID, index % GRID);
                let x = -6.0 + h * (i + 1) as f64;
                let y = -6.0 + h * (j + 1) as f64;
                let mut sum = (0.5 * (x * x + y * y) + 0.3 * x * y - 4.0 * edge) * v[index];
                if i > 0 {
                    sum += edge * v[index - GRID];
                }
                if j > 0 {
                    sum += edge * v[index - 1];
                }
                if i + 1 < GRID {
                    sum += edge * v[index + GRID];
                }
                if j + 1 < GRID {
                    sum += edge * v[index + 1];
                }
                sum
            })
            .collect::<Vec<_>>()
    };
    across_routes(
        include_str!("../../tests/fixtures/numerical/coupled-hamiltonian.flx"),
        &[],
        |arm, result| {
            let output = stdout(arm, result);
            let lines = output.lines().collect::<Vec<_>>();
            assert_eq!(lines.len(), 4, "{arm}");
            assert_eq!((lines[0], lines[2]), ("[6]", "[36 6]"), "{arm}");
            verify(
                &numbers(lines[1]),
                &numbers(lines[3]),
                &expected,
                36,
                25.0,
                multiply,
                arm,
            );
        },
    );
}

#[test]
fn empty_indefinite_bad_shape_bad_range_and_asymmetry_remain_typed() {
    const SOURCE: &str = r#"
<< lin
blank:[r] := []
empty := form [0n 0n] blank
rect := form [1n 2n] [1r 2r]
vector := form [1n] [0r]
a := :r (form [3n 3n] [-3z 0z 0z 0z 0z 0z 0z 0z 2z])
asymmetric := form [2n 2n] [1r 2r 2.0000000000000004r 1r]
overflowing := form [2n 2n] [1e308r 1e308r 1e308r 1e308r]
missing:?.{values:array[r], vectors:array[r]} := ?0
ev := ^= lin.eigh empty =>
    _ : ?! missing
!^ =>
    ! print (dim .values ev, dim .vectors ev)
    ! print lin.eigvalsh empty
    ! print lin.eigvalsh a
    ! print lin.eigh rect
    ! print lin.eigvalsh vector
    ! print lin.eigh_range 0n 0n rect
    ! print lin.eigh_range 1n 1n empty
    ! print lin.eigvalsh_range 0n 1n a
    ! print lin.eigh_range 2n 1n a
    ! print lin.eigvalsh_range 1n 4n a
    ! print lin.eigh asymmetric
    ! print lin.eigvalsh overflowing
"#;
    across_routes(SOURCE, &[], |arm, result| {
        assert_eq!(
            stdout(arm, result),
            concat!(
                "([0], [0 0])\nok array [0] []\nok array [3] [-3 0 2]\n",
                "err badshape\nerr badshape\nerr badshape\n",
                "err badrange\nerr badrange\nerr badrange\nerr badrange\n",
                "err nonsymmetric\nerr nonfinite\n",
            ),
            "{arm}"
        );
    });
}

#[test]
fn exact_arrays_require_an_explicit_real_conversion() {
    let fixture = Script::canonical(
        "flux-spectrum-domain",
        "spectrum.flx",
        r#"
<< lin
a := form [1n 1n] [1z]
out := lin.eigvalsh a
!^ =>
    ! print out
"#,
    );
    let output = fixture.run(Some("check"));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && output.stdout.is_empty(),
        "{error}"
    );
    assert!(
        error.contains("array[r]") && error.contains("array[z]"),
        "{error}"
    );
}

#[test]
fn work_exhaustion_cannot_be_returned_as_a_linerr_or_publish_values() {
    const SOURCE: &str = r#"
<< lin
a := form [5n 5n] [
    2r -1r  0r  0r  0r
   -1r  2r -1r  0r  0r
    0r -1r  2r -1r  0r
    0r  0r -1r  2r -1r
    0r  0r  0r -1r  2r
]
!^ =>
    ! print "before"
    ! print lin.eigh_range 2n 4n a
    ! print "after"
"#;
    across_routes(SOURCE, &[("FLUX_MAX_WORK", "100")], |arm, result| {
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success(), "{arm}");
        assert_eq!(result.stdout, b"before\n", "{arm}: {error}");
        assert!(
            error.contains("R0001")
                && error.contains("prototype execution limit exhausted")
                && error.contains("lin.eigh_range"),
            "{arm}: {error}"
        );
    });
}

#[test]
fn cancellation_after_an_ordered_effect_stays_fatal_in_checked_execution() {
    use flux_lang::{
        hir_eval::with_registrum, parser, semantic, CancellationToken, FsInput, RuntimeOptions,
    };
    use std::io::{self, Write};

    struct CancelOnLine {
        token: CancellationToken,
        output: Vec<u8>,
    }
    impl Write for CancelOnLine {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.output.extend_from_slice(bytes);
            if self.output.ends_with(b"before\n") {
                self.token.cancel();
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let syntax = parser::parse(
        r#"
<< lin
a := form [2n 2n] [2r 1r 1r 3r]
!^ =>
    ! print "before"
    ! print lin.eigvalsh a
    ! print "after"
"#,
    )
    .unwrap();
    let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        for registrum in [false, true] {
            let mut sink = CancelOnLine {
                token: CancellationToken::new(),
                output: Vec::new(),
            };
            let token = sink.token.clone();
            let error = with_registrum(registrum, || {
                checked.run_with_host_cancellation(
                    &mut FsInput,
                    &mut io::empty(),
                    &[],
                    &mut sink,
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                    &token,
                )
            })
            .unwrap_err();
            assert_eq!(error.message, "R0001: execution cancelled");
            assert_eq!(sink.output, b"before\n");
        }
    }
}

#[test]
fn matrix_free_known_operator_returns_verified_ritz_pairs_and_typed_failures() {
    const SOURCE: &str = r#"
<< lin
weights := form [4n] [-3r 1r 2r 7r]
diagonal(v: array[r]): array[r] := * weights v
identity(v: array[r]): array[r] := v
too_short(v: array[r]): array[r] := form [1n] [0r]
good := .{basis := 4n, max_restarts := 0n, tolerance := 1e-11r}
limited := .{basis := 2n, max_restarts := 0n, tolerance := 1e-14r}
invalid := .{basis := 4n, max_restarts := 0n, tolerance := 0r}
missing:?.{values:array[r], vectors:array[r], residuals:array[r], iterations:n} := ?0
ritz := ^= lin.eigsh_apply 4n 2n diagonal good =>
    _ : ?! missing
multiple := ^= lin.eigsh_apply 4n 2n identity good =>
    _ : ?! missing
!^ =>
    ! print (,. .values ritz)
    ! print (,. .vectors ritz)
    ! print (,. .residuals ritz)
    ! print .iterations ritz
    ! print (,. .values multiple)
    ! print (,. .vectors multiple)
    ! print lin.eigsh_apply 4n 0n diagonal good
    ! print lin.eigsh_apply 4n 1n diagonal invalid
    ! print lin.eigsh_apply 4n 1n too_short good
    ! print lin.eigsh_apply 4n 1n diagonal limited
"#;
    across_routes(SOURCE, &[], |arm, result| {
        let output = stdout(arm, result);
        let lines = output.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 10, "{arm}");
        verify(
            &numbers(lines[0]),
            &numbers(lines[1]),
            &[-3.0, 1.0],
            4,
            7.0,
            |v| {
                v.iter()
                    .zip([-3., 1., 2., 7.])
                    .map(|(a, b)| a * b)
                    .collect()
            },
            arm,
        );
        let residuals: Vec<f64> = numbers(lines[2]);
        assert_eq!(residuals.len(), 2, "{arm}");
        assert!(
            residuals.iter().all(|&v| (0.0..=3e-11).contains(&v)),
            "{arm}: {residuals:?}"
        );
        assert!(lines[3].parse::<usize>().unwrap() > 0, "{arm}");
        verify(
            &numbers(lines[4]),
            &numbers(lines[5]),
            &[1.0, 1.0],
            4,
            1.0,
            |v| v.to_vec(),
            arm,
        );
        assert_eq!(
            lines[6..],
            [
                "err badrange",
                "err badtol",
                "err badshape",
                "err noconverge"
            ],
            "{arm}"
        );
    });
}
