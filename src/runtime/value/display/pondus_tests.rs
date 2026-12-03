use super::*;
use crate::{
    hir_eval::Control,
    parser::parse,
    semantic::{prepare, Mode},
    CancellationToken, FsInput, HostCapabilities, HostCapability, HostEnvironment, RuntimeOptions,
};
use std::io::{self, Write};

fn options(work: usize) -> RuntimeOptions {
    let mut options = RuntimeOptions::default();
    options.resources.max_work = work;
    options
}

#[test]
fn pondus_printer_uses_the_existing_counter_at_the_original_checkpoints() {
    let span = Span::new(13, 19);
    let owner = resources::enter(options(2)).unwrap();
    let budget = owner.work();
    let mut printer = Printer::new(129, span);

    // Suspending a scope does not transfer its allowance to the nested run.
    {
        let child = resources::enter(options(3)).unwrap();
        child.work().charge(3).unwrap();
        assert_eq!(child.work().remaining(), 0);
        assert_eq!(budget.remaining(), 2);
    }
    for _ in 0..INCLUDED_NODES {
        printer.visit().map_err(Control::into_error).unwrap();
    }
    assert_eq!(budget.remaining(), 2);
    printer.visit().map_err(Control::into_error).unwrap();
    assert_eq!(budget.remaining(), 1);
    printer
        .text(&"x".repeat(128))
        .map_err(Control::into_error)
        .unwrap();
    assert_eq!(budget.remaining(), 0);
    assert_eq!(printer.bytes.len(), 128);

    let work = printer.text("x").unwrap_err().into_error();
    assert_eq!(work.message, format!("R0001: {}", resources::WORK_LIMIT));
    assert_eq!(work.structured().unwrap().primary, span);
    assert_eq!(printer.bytes.len(), 128);
    let limit = printer.text("xy").unwrap_err().into_error();
    assert_eq!(limit.message, format!("R0001: {OUTPUT_LIMIT}"));
    assert_eq!(limit.structured().unwrap().primary, span);

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let _cancel = cancellation::Scope::enter(Some(&cancelled));
    let printer = Printer::new(129, span);
    printer.basic_visits.set(0);
    let stopped = printer.visit().unwrap_err().into_error();
    assert_eq!(
        stopped.message,
        format!("R0001: {}", cancellation::CANCELLED)
    );
    assert_eq!(stopped.structured().unwrap().primary, span);
    assert_eq!(budget.remaining(), 0);
}

struct ReentrantWriter<F> {
    first: Option<F>,
    bytes: Vec<u8>,
}

impl<F: FnOnce()> Write for ReentrantWriter<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(first) = self.first.take() {
            first();
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn pondus_writer_reentry_does_not_spend_outer_work_or_reorder_fatal_stops() {
    let input = std::iter::repeat_n("12345z", 16)
        .collect::<Vec<_>>()
        .join(" ");
    let source = format!("!^ =>\n    ! print [{input}]\n    ! print \"last\"\n");
    let parsed = parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let nested_source = "! =>\n    + 9n 1n\n";
    let nested = parse(nested_source).unwrap();
    let nested = prepare(&nested, Mode::Script).unwrap();
    let count = Cell::new(0);

    let reenter = || {
        count.set(count.get() + 1);
        let fault = nested
            .run_with_host_options(
                &mut FsInput,
                &mut io::empty(),
                &[],
                &mut Vec::new(),
                options(1),
            )
            .unwrap_err();
        assert_eq!(fault.start, nested_source.find("+ 9n").unwrap());
        assert_eq!(fault.message, format!("R0001: {}", resources::WORK_LIMIT));
    };
    let mut expected = Vec::new();
    let (_, profile) = prepared
        .run_with_host_resource_metrics(
            &mut FsInput,
            &mut io::empty(),
            &[],
            &mut expected,
            RuntimeOptions::default(),
        )
        .unwrap();
    let allowed = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);

    let run = |cap, sink: &mut dyn Write| {
        prepared
            .run_in_host(
                HostEnvironment {
                    files: &mut FsInput,
                    stdin: &mut io::empty(),
                    arguments: &[],
                    stdout: sink,
                    capabilities: allowed,
                },
                options(cap),
            )
            .map(|output| output.status)
    };
    for cap in [profile.work_units - 1, profile.work_units] {
        let mut reference = Vec::new();
        let old = run(cap, &mut reference);
        count.set(0);
        let mut writer = ReentrantWriter {
            first: Some(reenter),
            bytes: Vec::new(),
        };
        let result = run(cap, &mut writer);
        assert_eq!(result, old);
        assert_eq!(writer.bytes, reference);
        assert_eq!(count.get(), 1);
        if cap == profile.work_units {
            assert_eq!(result, Ok(0));
            assert_eq!(writer.bytes, expected);
        } else {
            assert_eq!(
                result.unwrap_err().message,
                format!("R0001: {}", resources::WORK_LIMIT)
            );
        }
    }

    let mut writer = ReentrantWriter {
        first: Some(reenter),
        bytes: Vec::new(),
    };
    count.set(0);
    let denied = prepared
        .run_in_host(
            HostEnvironment {
                files: &mut FsInput,
                stdin: &mut io::empty(),
                arguments: &[],
                stdout: &mut writer,
                capabilities: HostCapabilities::NONE,
            },
            options(profile.work_units),
        )
        .unwrap_err();
    assert!(denied.message.starts_with("R0101:"), "{denied:?}");
    assert!(denied.message.contains("denied stdout"), "{denied:?}");
    assert!(writer.bytes.is_empty());
    assert_eq!(count.get(), 0);

    let cancel = CancellationToken::new();
    let mut writer = ReentrantWriter {
        first: Some(|| {
            reenter();
            cancel.cancel();
        }),
        bytes: Vec::new(),
    };
    let cancelled = prepared
        .run_in_host_cancellation(
            HostEnvironment {
                files: &mut FsInput,
                stdin: &mut io::empty(),
                arguments: &[],
                stdout: &mut writer,
                capabilities: allowed,
            },
            options(profile.work_units),
            &cancel,
        )
        .unwrap_err();
    assert_eq!(cancelled.start, source.find("! print [").unwrap());
    assert_eq!(
        cancelled.message,
        format!("R0001: {}", cancellation::CANCELLED)
    );
    let break_at = expected.iter().position(|&byte| byte == b'\n').unwrap();
    assert_eq!(writer.bytes, expected[..break_at]);
    assert_eq!(count.get(), 1);
}
