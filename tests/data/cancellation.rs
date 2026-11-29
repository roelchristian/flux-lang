use flux_lang::{
    diagnostic::Category,
    hir::{BoundaryId, ExprId, ExprKind, LiftMode},
    hir_eval, parser,
    semantic::{prepare, Mode, Policy},
    CancellationToken, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::io::{self, Cursor};

const RECOVERING: &str = r#"
<< "io"
! =>
    (^= ! io.print "already done" =>
        _ : ()
    )
    shown := (^= ! io.read "virtual/input" =>
        _ : "recovered"
    )
    (^= ! io.print shown =>
        _ : ()
    )
    ()
"#;

struct Input {
    signal: Option<CancellationToken>,
    calls: usize,
    result: io::Result<&'static [u8]>,
}

impl RuntimeInput for Input {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        assert_eq!(path, "virtual/input");
        self.calls += 1;
        if let Some(token) = &self.signal {
            token.cancel();
            // Reentrant ordinary execution must not inherit this cancelled run.
            assert_eq!(
                flux_lang::run_source_with_syntax(
                    "!{ ^= ! print \"inner\" { _ : (); }; () };",
                    flux_lang::SyntaxPolicy::Historical,
                )
                .unwrap()
                .stdout,
                "inner\n",
            );
        }
        match &self.result {
            Ok(data) => Ok(OpenedInput {
                reader: Box::new(Cursor::new(*data)),
                byte_len: Some(data.len() as u64),
            }),
            Err(error) => Err(error.kind().into()),
        }
    }
}

#[test]
fn cancellation_before_execution_or_during_host_read_is_fatal_and_preserves_effect_order() {
    let program = parser::parse(RECOVERING).unwrap();
    let prepared = prepare(&program, Mode::Script, Policy::TypedOnly).unwrap();
    let mut output = Vec::new();

    let early = CancellationToken::new();
    let signal = early.clone();
    std::thread::spawn(move || signal.cancel()).join().unwrap();
    let mut input = Input {
        signal: None,
        calls: 0,
        result: Ok(b"ordinary"),
    };
    let result = prepared
        .run_with_host_cancellation(
            &mut input,
            &mut io::empty(),
            &[],
            &mut output,
            RuntimeOptions::default(),
            &early,
        )
        .unwrap_err();
    assert_eq!(result.message, "R0001: execution cancelled");
    assert_eq!(input.calls, 0);
    assert!(output.is_empty());

    // Even when the in-flight read returns a recoverable I/O error, the
    // cancellation checkpoint never turns the interrupt into an outcome.
    for result in [Ok(&b"ordinary"[..]), Err(io::ErrorKind::NotFound.into())] {
        let during = CancellationToken::new();
        let mut input = Input {
            signal: Some(during.clone()),
            calls: 0,
            result,
        };
        let error = prepared
            .run_with_host_cancellation(
                &mut input,
                &mut io::empty(),
                &[],
                &mut output,
                RuntimeOptions::default(),
                &during,
            )
            .unwrap_err();
        let diagnostic = error.structured().unwrap();
        assert_eq!(diagnostic.category, Category::RuntimeDomain);
        assert_eq!(error.message, "R0001: execution cancelled");
        assert_eq!(error.start, RECOVERING.find("! io.read").unwrap());
        assert_eq!(input.calls, 1);
        assert_eq!(output, b"already done\n");
        output.clear();
    }

    // The token and its resource scope are restored rather than poisoning
    // the next run on this same host thread.
    prepared.run_with_io(&mut input, &mut output).unwrap();
    assert_eq!(output, b"already done\nordinary\n");
}

#[test]
fn controlled_raw_hir_validates_before_evaluation_even_when_cancelled() {
    let parsed = parser::parse(RECOVERING).unwrap();
    let ready = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    let original = ready.hir().unwrap();
    let token = CancellationToken::new();
    token.cancel();
    let corruptions: [fn(&mut flux_lang::hir::HirProgram); 6] = [
        |hir| hir.entry = Some(ExprId(usize::MAX)),
        |hir| hir.arena.clear(),
        |hir| {
            let id = hir.entry.unwrap();
            let ExprKind::Block { tail, .. } = &mut hir.arena[id.0].kind else {
                panic!("fixture entry must be an action block");
            };
            *tail = Some(id);
        },
        |hir| {
            let index = hir.entry.unwrap().0;
            hir.arena[index].lift_mode = Some(LiftMode::ArrayPair);
        },
        |hir| {
            let index = hir.entry.unwrap().0;
            hir.arena[index].source_id = hir.arena[0].source_id;
        },
        |hir| {
            let index = hir.entry.unwrap().0;
            hir.arena[index].kind = ExprKind::Raise {
                boundary: BoundaryId(usize::MAX),
                payload: ExprId(0),
            };
        },
    ];
    for (case, corrupt) in corruptions.into_iter().enumerate() {
        let mut hir = original.clone();
        corrupt(&mut hir);
        let mut input = Input {
            signal: None,
            calls: 0,
            result: Ok(b"ordinary"),
        };
        let mut out = Vec::new();
        let error = hir_eval::run_with_host_cancellation(
            &hir,
            &mut input,
            &mut io::empty(),
            &[],
            &mut out,
            RuntimeOptions::default(),
            &token,
        )
        .unwrap_err();
        assert_ne!(error.message, "R0001: execution cancelled", "case {case}");
        assert_eq!(input.calls, 0);
        assert!(out.is_empty());
    }
}

#[test]
fn expired_host_deadline_admits_no_effect_in_prepared_or_strict_hir_runs() {
    let program = parser::parse(RECOVERING).unwrap();
    let prepared = prepare(&program, Mode::Script, Policy::TypedOnly).unwrap();
    let hir = prepared.hir().unwrap();
    let token = CancellationToken::with_deadline(std::time::Instant::now());
    for strict in [false, true] {
        let mut input = Input {
            signal: None,
            calls: 0,
            result: Ok(b"ordinary"),
        };
        let mut output = Vec::new();
        let mut stdin = io::empty();
        let options = RuntimeOptions::default();
        let result = if strict {
            hir_eval::run_with_host_cancellation(
                hir,
                &mut input,
                &mut stdin,
                &[],
                &mut output,
                options,
                &token,
            )
        } else {
            prepared.run_with_host_cancellation(
                &mut input,
                &mut stdin,
                &[],
                &mut output,
                options,
                &token,
            )
        };
        assert_eq!(result.unwrap_err().message, "R0001: execution cancelled");
        assert_eq!(input.calls, 0);
        assert!(output.is_empty());
    }
}
