use flux_lang::{
    hir::{ExecutionIr, EXECUTION_IR_REVISION},
    hir_eval, parser,
    semantic::{self, Mode, Policy},
    FsInput, HostCapabilities, HostCapability, HostEnvironment, RuntimeOptions,
};

#[test]
fn prepared_and_independently_readmitted_ir_use_the_same_reference_execution() {
    let source = parser::parse("!^ =>\n    ! print (+ 20z 22z)\n").unwrap();
    let prepared = semantic::prepare(&source, Mode::Script, Policy::TypedOnly).unwrap();
    let built = prepared.execution_ir();
    assert!(std::ptr::eq(built.program(), prepared.hir().unwrap()));
    assert_eq!(built.revision(), EXECUTION_IR_REVISION);
    let verified = ExecutionIr::admit(built.program()).unwrap();
    for ir in [built, verified] {
        let mut stdout = Vec::new();
        let output = hir_eval::run_admitted_in_host(
            ir,
            HostEnvironment {
                files: &mut FsInput,
                stdin: &mut std::io::empty(),
                arguments: &[],
                stdout: &mut stdout,
                capabilities: HostCapabilities::NONE.with(HostCapability::ConsoleOutput),
            },
            RuntimeOptions::default(),
            None,
        )
        .unwrap();
        assert_eq!(output.status, 0);
        assert_eq!(stdout, b"42\n");
    }
}

#[test]
fn execution_ir_revalidates_modified_raw_graphs() {
    use flux_lang::{diagnostic::Category, hir::ExprId};

    let source = parser::parse("! =>\n    1n\n").unwrap();
    let prepared = semantic::prepare(&source, Mode::Script, Policy::TypedOnly).unwrap();
    let mut raw = prepared.execution_ir().program().clone();
    raw.entry = Some(ExprId(raw.arena.len()));
    let result = ExecutionIr::admit(&raw).unwrap_err();
    assert_eq!(result.structured().unwrap().category, Category::InvalidHir);
}

#[test]
fn admitted_ir_does_not_cache_host_authority_or_ignore_cancellation() {
    use flux_lang::{CancellationToken, OpenedInput, RuntimeInput};
    use std::io::{self, Cursor};

    #[derive(Default)]
    struct FileService(usize);

    impl RuntimeInput for FileService {
        fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
            assert_eq!(path, "fixture");
            self.0 += 1;
            Ok(OpenedInput {
                reader: Box::new(Cursor::new(b"allowed")),
                byte_len: Some(7),
            })
        }
    }

    let source = parser::parse(
        r#"
<< io
pending := io.read "fixture"
!^ =>
    ! print (! pending)
"#,
    )
    .unwrap();
    let prepared = semantic::prepare(&source, Mode::Script, Policy::TypedOnly).unwrap();
    let ir = prepared.execution_ir();
    let allowed = HostCapabilities::NONE
        .with(HostCapability::ConsoleOutput)
        .with(HostCapability::FileRead);
    let run = |files: &mut FileService, caps, token| {
        let mut stdout = Vec::new();
        let result = hir_eval::run_admitted_in_host(
            ir,
            HostEnvironment {
                files,
                stdin: &mut io::empty(),
                arguments: &[],
                stdout: &mut stdout,
                capabilities: caps,
            },
            RuntimeOptions::default(),
            token,
        );
        (result, stdout)
    };
    let mut files = FileService::default();
    let (result, output) = run(&mut files, allowed.without(HostCapability::FileRead), None);
    assert!(result.is_ok());
    let output = String::from_utf8(output).unwrap();
    assert_eq!(output, "err denied fixture\n");
    assert_eq!(files.0, 0);
    let (result, output) = run(&mut files, allowed, None);
    assert_eq!(result.unwrap().status, 0);
    assert_eq!(output, b"ok allowed\n");
    assert_eq!(files.0, 1);
    let (result, output) = run(&mut files, allowed.without(HostCapability::FileRead), None);
    assert_eq!(result.unwrap().status, 0);
    assert_eq!(output, b"err denied fixture\n");
    assert_eq!(files.0, 1);

    let cancel = CancellationToken::new();
    cancel.cancel();
    let (result, output) = run(&mut files, allowed, Some(&cancel));
    assert_eq!(result.unwrap_err().message, "R0001: execution cancelled");
    assert!(output.is_empty());
    assert_eq!(files.0, 1);
}
