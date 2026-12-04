use flux_lang::{
    parser,
    semantic::{prepare, Mode, Prepared},
    Error, FsInput, RuntimeOptions,
};
use std::io::{self, Write};

const SOURCE: &str = include_str!("../../tests/fixtures/sorting/cancellation-order.flx");
const EXPECTED: &[u8] = b"before\n[0b 1b 0b]\n[2 1 3]\n";

fn observe(
    program: &Prepared<'_>,
    output: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<(), Error> {
    program
        .run_with_host_options(&mut FsInput, &mut io::empty(), &[], output, options)
        .map(|result| assert_eq!(result.status, 0))
}

struct Reentrant<F> {
    bytes: Vec<u8>,
    once: Option<F>,
}

impl<F: FnOnce()> Write for Reentrant<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(reenter) = self.once.take() {
            // This host callback is while publishing the first line, just
            // before the parent enters its first metered ordering operation.
            assert_eq!(self.bytes, b"before\n");
            reenter();
        }
        Ok(())
    }
}

#[test]
fn pondus_reentrant_host_restores_the_sort_and_lift_comparison_owner() {
    let parsed = parser::parse(SOURCE).unwrap();
    let outer = prepare(&parsed, Mode::Script).unwrap();
    let text = "c".repeat(193);
    let inner_source = format!("v := \"{text}\"\n!^ =>\n    ! print (< v v)\n");
    let parsed = parser::parse(&inner_source).unwrap();
    let inner = prepare(&parsed, Mode::Script).unwrap();

    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        let mut out = Vec::new();
        let (_, report) = outer
            .run_with_host_resource_metrics(&mut FsInput, &mut io::empty(), &[], &mut out, options)
            .unwrap();
        assert_eq!(out, EXPECTED);

        let mut inner_out = Vec::new();
        let (_, inner_report) = inner
            .run_with_host_resource_metrics(
                &mut FsInput,
                &mut io::empty(),
                &[],
                &mut inner_out,
                options,
            )
            .unwrap();
        assert_eq!(inner_out, b"0b\n");
        let mut depleted = options;
        depleted.resources.max_work = inner_report.work_units - 3;
        let mut lift_failures = 0;
        let mut grade_failures = 0;
        for fuel in 1..=report.work_units + 1 {
            let mut limited = options;
            limited.resources.max_work = fuel;
            let mut plain = Vec::new();
            let result = observe(&outer, &mut plain, limited);
            let mut entered = 0;
            let mut nested = Reentrant {
                bytes: Vec::new(),
                once: Some(|| {
                    // Both inner runs reach the metered comparison. The
                    // second fails at its own variable-width charge.
                    let mut output = Vec::new();
                    observe(&inner, &mut output, options).unwrap();
                    assert_eq!(output, b"0b\n");
                    let mut output = Vec::new();
                    let error = observe(&inner, &mut output, depleted).unwrap_err();
                    assert_eq!(error.message, "R0001: prototype execution limit exhausted");
                    assert_eq!(error.start, inner_source.find("(< v v)").unwrap());
                    assert!(output.is_empty());
                    entered += 1;
                }),
            };
            assert_eq!(
                observe(&outer, &mut nested, limited),
                result,
                "optimize={optimize}, fuel={fuel}",
            );
            assert_eq!(nested.bytes, plain, "optimize={optimize}, fuel={fuel}");
            assert_eq!(entered, usize::from(plain.starts_with(b"before\n")));
            match result {
                Ok(()) => assert_eq!(plain, EXPECTED),
                Err(error) => {
                    assert_eq!(error.message, "R0001: prototype execution limit exhausted");
                    lift_failures +=
                        usize::from(SOURCE[error.start..].starts_with("(< keys bravo)"));
                    grade_failures +=
                        usize::from(SOURCE[error.start..].starts_with("(arr.grade &. keys)"));
                }
            }
        }
        assert!(lift_failures > 0 && grade_failures > 0);
    }
}
