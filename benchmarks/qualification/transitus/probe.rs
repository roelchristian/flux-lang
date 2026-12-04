//! Stand-alone acceptance client, linked to each revision's matching rlib.
use flux_lang::{
    hir::{ExecutionIr, ExprKind, Target},
    hir_eval::run_admitted_in_host,
    parser, run_source_with_options,
    semantic::{prepare, Mode},
    CancellationToken, HostCapabilities, HostCapability, HostEnvironment, OpenedInput,
    RuntimeInput, RuntimeOptions,
};
use std::io::{self, Cursor};

const READS: &str = r#"<< io
read(path:s) := ! =>
    ! io.read path
first := read "first"
second := read "second"
"#;

const REPLAY: &str = r#"!^ =>
    a := ^? ! first
    b := ^? ! second
    c := ^? ! first
    ! print (a,b,c)
"#;

const RECOVER: &str = r#"!^ =>
    ! print "before"
    a := ^= (! first) =>
        _ : "recovered"
    ! print a
    b := ^? ! second
    ! print b
"#;

#[derive(Default)]
struct Inputs {
    opens: Vec<String>,
    interrupt: Option<CancellationToken>,
}

impl RuntimeInput for Inputs {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.opens.push(path.to_owned());
        if let Some(token) = &self.interrupt {
            token.cancel();
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(OpenedInput {
            reader: Box::new(Cursor::new(path.as_bytes().to_vec())),
            byte_len: Some(path.len() as u64),
        })
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => probe(),
        // The same source must compile against the pinned historical oracle,
        // which predates explicit backend selection. Only the separately
        // identified candidate client may name that API or accept this flag.
        #[cfg(transitus_candidate)]
        [flag] if flag == "--candidate-vm" => flux_lang::ExecutionBackend::Vm.during(probe),
        _ => {
            eprintln!("unexpected embedding probe arguments: {args:?}");
            std::process::exit(2);
        }
    }
}

fn probe() {
    let options = RuntimeOptions {
        optimize: match std::env::var("FLUX_OPTIMIZE").as_deref() {
            Ok("0") => false,
            Ok("1") => true,
            _ => panic!("set FLUX_OPTIMIZE to 0 or 1"),
        },
        ..RuntimeOptions::default()
    };
    let direct = run_source_with_options("!^ =>\n    ! print (+ 20z 22z)\n", options).unwrap();
    assert_eq!((direct.status, direct.stdout.as_str()), (0, "42\n"));

    let active_source = format!("{READS}{REPLAY}");
    let active_parsed = parser::parse(&active_source).unwrap();
    let active = prepare(&active_parsed, Mode::Script).unwrap();
    let passive_parsed = parser::parse(&format!("{READS}! =>\n    ()\n")).unwrap();
    let passive = prepare(&passive_parsed, Mode::Script).unwrap();
    let mut input = Inputs::default();
    let mut stdout = Vec::new();
    macro_rules! host {
        ($grants:expr) => {
            HostEnvironment {
                files: &mut input,
                stdin: &mut io::empty(),
                arguments: &[],
                stdout: &mut stdout,
                capabilities: $grants,
            }
        };
    }
    passive
        .run_in_host(host!(HostCapabilities::NONE), options)
        .unwrap();
    let denied = active
        .run_in_host(host!(HostCapabilities::NONE), options)
        .unwrap_err();
    assert!(denied.message.contains("denied first"), "{denied:?}");
    assert!(input.opens.is_empty());
    assert!(stdout.is_empty());

    let grants = HostCapabilities::NONE
        .with(HostCapability::FileRead)
        .with(HostCapability::ConsoleOutput);
    let admitted = ExecutionIr::admit(active.execution_ir().program()).unwrap();
    run_admitted_in_host(admitted, host!(grants), options, None).unwrap();
    assert_eq!(input.opens, ["first", "second", "first"]);
    assert_eq!(stdout, b"(first, second, first)\n");

    input.opens.clear();
    stdout.clear();
    let token = CancellationToken::new();
    input.interrupt = Some(token.clone());
    let cancel_source = format!("{READS}{RECOVER}");
    let cancel_parsed = parser::parse(&cancel_source).unwrap();
    let cancel = prepare(&cancel_parsed, Mode::Script).unwrap();
    let error = cancel
        .run_in_host_cancellation(host!(grants), options, &token)
        .unwrap_err();
    assert_eq!(error.message, "R0001: execution cancelled");
    assert_eq!(error.start, cancel_source.find("! io.read").unwrap());
    assert_eq!(input.opens, ["first"]);
    assert_eq!(stdout, b"before\n");

    let abstract_source = "map(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x\n";
    let abstract_parsed = parser::parse(abstract_source).unwrap();
    let abstract_program = prepare(&abstract_parsed, Mode::Script).unwrap();
    let mut forged = abstract_program.execution_ir().program().clone();
    let forged_head = forged
        .arena
        .iter_mut()
        .find_map(|node| match &mut node.kind {
            ExprKind::Call(Target::Contextual(_, head), _) => Some(head),
            _ => None,
        })
        .expect("fixture must use contextual evidence");
    *forged_head = u32::MAX;
    assert!(ExecutionIr::admit(&forged).is_err());
    println!("embedding: source, prepared, admitted, authority, replay, cancel, malformed HIR");
}
