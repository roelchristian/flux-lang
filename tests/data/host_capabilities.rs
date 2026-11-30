use flux_lang::{
    hir_eval, parser,
    semantic::{prepare, Mode, Policy},
    HostCapabilities, HostCapability, HostEnvironment, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::io::{self, Cursor};

#[derive(Default)]
struct Files {
    opened: Vec<String>,
}

impl RuntimeInput for Files {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.opened.push(path.to_owned());
        Ok(OpenedInput {
            reader: Box::new(Cursor::new(b"hello")),
            byte_len: Some(5),
        })
    }
}

#[test]
fn permissions_are_checked_on_force_and_specific_to_each_run() {
    let parsed = parser::parse(
        r#"
<< "io"
<< "sys"
unused := sys.env "FLUX_POTESTAS_NOT_FORCED"
unused_write := io.write "never-written" "ignored"
read := io.read "injected.txt"
!^ =>
    value := ^? ! read
    ^? ! print value
"#,
    )
    .unwrap();
    let program = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    let mut files = Files::default();
    let mut stdout = Vec::new();
    let mut stdin = Cursor::new(b"untouched");
    let options = RuntimeOptions::default();

    let denied = program
        .run_in_host(
            HostEnvironment {
                files: &mut files,
                stdin: &mut stdin,
                arguments: &[],
                stdout: &mut stdout,
                capabilities: HostCapabilities::NONE,
            },
            options,
        )
        .unwrap_err();
    assert!(denied.message.contains("denied injected.txt"), "{denied:?}");
    assert!(files.opened.is_empty());
    assert!(stdout.is_empty());

    let grants = HostCapabilities::NONE.with(HostCapability::FileRead);
    let denied = hir_eval::run_in_host(
        program.hir().unwrap(),
        HostEnvironment {
            files: &mut files,
            stdin: &mut stdin,
            arguments: &[],
            stdout: &mut stdout,
            capabilities: grants,
        },
        options,
    )
    .unwrap_err();
    assert!(denied.message.contains("denied stdout"), "{denied:?}");
    assert_eq!(files.opened, ["injected.txt"]);
    assert!(stdout.is_empty());

    program
        .run_in_host(
            HostEnvironment {
                files: &mut files,
                stdin: &mut stdin,
                arguments: &[],
                stdout: &mut stdout,
                capabilities: grants.with(HostCapability::ConsoleOutput),
            },
            options,
        )
        .unwrap();
    assert_eq!(files.opened, ["injected.txt", "injected.txt"]);
    assert_eq!(stdout, b"hello\n");
    assert_eq!(stdin.position(), 0);
}

#[test]
fn denial_preserves_checked_error_domains_and_does_not_touch_host() {
    let parsed = parser::parse(
        r#"
<< "io"
<< "csv"
<< "fs"
<< "sys"
<< "arrow"
row :: { item:z }
rows : #row := #[]
inc(acc:n, b:#row) := (acc, 0b)
!^ =>
    a := ! io.readln
    b := ! fs.ls "list"
    c := ! fs.exists "exists"
    d := ! fs.mkdir "mkdir"
    e := ! sys.env "FLUX_POTESTAS_NO_ACCESS"
    f := ! csv.read "read.csv"
    g := ! arrow.fold_until "read.arrow" 0n &inc
    h := ! csv.write "write.csv" rows
    i := ! arrow.write "write.arrow" rows
    j := ! io.write "write.txt" "no"
    ^? ! print (a,b,c,d,e,f,g,h,i,j)
"#,
    )
    .unwrap();
    let program = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    let mut files = Files::default();
    let mut stdout = Vec::new();
    let mut stdin = Cursor::new(b"untouched");
    program
        .run_in_host(
            HostEnvironment {
                files: &mut files,
                stdin: &mut stdin,
                arguments: &[],
                stdout: &mut stdout,
                capabilities: HostCapabilities::NONE.with(HostCapability::ConsoleOutput),
            },
            RuntimeOptions::default(),
        )
        .unwrap();
    assert!(stdout.starts_with(b"("));
    let stdout = String::from_utf8(stdout).unwrap();
    for subject in [
        "stdin",
        "list",
        "exists",
        "mkdir",
        "FLUX_POTESTAS_NO_ACCESS",
        "read.csv",
        "read.arrow",
        "write.csv",
        "write.arrow",
        "write.txt",
    ] {
        assert!(stdout.contains(&format!("denied {subject}")), "{stdout}");
    }
    assert!(stdout.contains("dataio denied"), "{stdout}");
    assert!(stdout.contains("fileerr denied"), "{stdout}");
    assert!(files.opened.is_empty());
    assert_eq!(stdin.position(), 0);
}

#[test]
fn actions_without_a_result_cannot_forge_permission_or_recover_denial() {
    for (name, capability) in [
        ("args", HostCapability::Arguments),
        ("pid", HostCapability::ProcessId),
    ] {
        let src = format!("<< \"sys\"\n! =>\n    ignored := ! sys.{name}\n    ()\n");
        let parsed = parser::parse(&src).unwrap();
        let program = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
        for (permitted, grants) in [
            (false, HostCapabilities::NONE),
            (true, HostCapabilities::NONE.with(capability)),
        ] {
            let result = program.run_in_host(
                HostEnvironment {
                    files: &mut Files::default(),
                    stdin: &mut io::empty(),
                    arguments: &["injected".to_owned()],
                    stdout: &mut io::sink(),
                    capabilities: grants,
                },
                RuntimeOptions::default(),
            );
            if permitted {
                assert_eq!(result.unwrap().status, 0);
            } else {
                assert!(result
                    .unwrap_err()
                    .message
                    .contains("host capability denied"));
            }
        }
    }
}

#[test]
fn fatal_host_cancellation_still_precedes_a_granted_effect() {
    let parsed = parser::parse(
        r#"
<< "io"
!^ =>
    ^? ! print (^? ! io.read "injected.txt")
"#,
    )
    .unwrap();
    let program = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    let token = flux_lang::CancellationToken::new();
    token.cancel();
    let mut files = Files::default();
    let mut stdout = Vec::new();
    let result = program.run_in_host_cancellation(
        HostEnvironment {
            files: &mut files,
            stdin: &mut io::empty(),
            arguments: &[],
            stdout: &mut stdout,
            capabilities: HostCapabilities::ALL,
        },
        RuntimeOptions::default(),
        &token,
    );
    assert!(result.unwrap_err().message.contains("cancel"));
    assert!(files.opened.is_empty());
    assert!(stdout.is_empty());
}
