//! In-process semantic and resource contracts. CLI rendering/selection is
//! qualified by a selected set of explicit `equivalent_cli` callers.
use super::{configure_execution, piped_output, script_command, with_semantic_stack, TempDir};
use flux_lang::{
    hir, hir_eval, parser,
    semantic::{prepare, Mode, Prepared},
    Error, ExecutionBackend, FrameLimit, FsInput, IoLimits, RuntimeOptions,
};
use std::{io::Cursor, str::FromStr};

#[derive(Clone, Copy)]
pub enum Outcome<'a> {
    Ok(&'a str),
    Fault {
        stdout: &'a str,
        diagnostic: &'a [&'a str],
    },
}

impl<'a> Outcome<'a> {
    pub fn fault(stdout: &'a str, diagnostic: &'a [&'a str]) -> Self {
        Self::Fault { stdout, diagnostic }
    }
}

pub type PolicyCase<'a> = (Outcome<'a>, &'a [(&'a str, &'a str)]);

/// Check a rejection fixture without executing it. `None` requires path-owned
/// admission; a source-only fixture that is accepted fails the calling test.
pub fn source_rejection(source: &str) -> Option<Error> {
    with_semantic_stack(|| match parser::discover_imports(source, 0) {
        // The path loader also discovers imports before loading any of them.
        // A failure in that shared lexical pass needs no filesystem.
        Err(error) => Some(error),
        Ok(imports)
            if imports
                .iter()
                .all(|import| flux_lang::builtins::module_items(&import.path).is_some()) =>
        {
            match parser::parse(source) {
                Err(error) => Some(error),
                // Export interface admission uses path-owned module metadata,
                // even when no dependency imports are present.
                Ok(program) if !program.exports.is_empty() => None,
                Ok(program) => Some(
                    prepare(&program, Mode::Script)
                        .expect_err("semantic rejection fixture was accepted"),
                ),
            }
        }
        // Local, missing, unknown and invalid source imports belong to the
        // path-loader contract, rather than source-only semantic checking.
        Ok(_) => None,
    })
}

/// The complete CLI execution policy represented without process environment
/// mutation. Settings have the CLI's last-value-wins behavior.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Policy {
    pub options: RuntimeOptions,
    pub frames: FrameLimit,
    pub io: IoLimits,
}

impl Policy {
    pub fn from_limits(optimize: bool, limits: &[(&str, &str)]) -> Result<Self, String> {
        fn number<T: FromStr>(name: &str, value: &str) -> Result<T, String> {
            value
                .parse()
                .map_err(|_| format!("{name} must be a positive decimal integer"))
        }
        fn bytes(name: &str, value: &str) -> Result<Option<u64>, String> {
            value
                .parse()
                .map(Some)
                .map_err(|_| format!("{name} must be a nonnegative decimal integer"))
        }
        let mut policy = Self {
            options: RuntimeOptions {
                optimize,
                ..Default::default()
            },
            frames: FrameLimit::default(),
            io: IoLimits::default(),
        };
        // Apply all values before validating, matching Command::envs when a
        // setting is supplied more than once.
        let mut frames = policy.frames.get();
        for (index, &(name, value)) in limits.iter().enumerate() {
            if limits[index + 1..].iter().any(|&(later, _)| later == name) {
                continue;
            }
            let resources = &mut policy.options.resources;
            match name {
                "FLUX_MAX_RANK" => resources.max_rank = number(name, value)?,
                "FLUX_MAX_ELEMENTS" => resources.max_elements = number(name, value)?,
                "FLUX_MAX_MEMORY" => resources.max_memory = number(name, value)?,
                "FLUX_MAX_WORK" => resources.max_work = number(name, value)?,
                "FLUX_MAX_EXACT_BITS" => resources.max_exact_bits = number(name, value)?,
                "FLUX_MAX_NUMERIC_ITERATIONS" => {
                    resources.max_numeric_iterations = number(name, value)?;
                }
                "FLUX_MAX_DEPTH" => resources.max_depth = number(name, value)?,
                "FLUX_MAX_FRAMES" => frames = number(name, value)?,
                "FLUX_MAX_INPUT_BYTES" => policy.io.max_input_bytes = bytes(name, value)?,
                "FLUX_MAX_OUTPUT_BYTES" => policy.io.max_output_bytes = bytes(name, value)?,
                "FLUX_OPTIMIZE" => {
                    policy.options.optimize = match value {
                        "0" => false,
                        "1" => true,
                        _ => return Err("FLUX_OPTIMIZE must be 0 or 1".to_owned()),
                    };
                }
                _ => return Err(format!("unsupported semantic fixture setting {name}")),
            }
        }
        policy.frames = FrameLimit::new(frames).map_err(|error| error.to_string())?;
        policy
            .options
            .validate()
            .map_err(|error| error.to_string())?;
        Ok(policy)
    }

    fn during<T>(self, run: impl FnOnce(RuntimeOptions) -> T) -> T {
        self.frames.during(|| {
            self.io
                .during(|| ExecutionBackend::Default.during(|| run(self.options)))
        })
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Observation {
    status: u8,
    stdout: Vec<u8>,
    error: Option<Error>,
    diagnostic: String,
}

fn observe(
    prepared: &Prepared<'_>,
    source: &str,
    input: &[u8],
    independent: bool,
    policy: Policy,
) -> Observation {
    let mut stdout = Vec::new();
    let result = policy.during(|options| {
        if independent {
            // This public ingress independently verifies the HIR; it does not
            // borrow the prepared object's admission evidence.
            hir_eval::run_with_host_options(
                prepared.hir(),
                &mut FsInput,
                &mut Cursor::new(input),
                &[],
                &mut stdout,
                options,
            )
        } else {
            prepared.run_with_host_options(
                &mut FsInput,
                &mut Cursor::new(input),
                &[],
                &mut stdout,
                options,
            )
        }
    });
    match result {
        Ok(output) => Observation {
            status: output.status,
            stdout,
            error: None,
            diagnostic: String::new(),
        },
        Err(error) => Observation {
            status: 1,
            stdout,
            diagnostic: format!("{}\n", error.diagnostic("test.flx", source)),
            error: Some(error),
        },
    }
}

fn assert_expected(observed: &Observation, expected: Outcome<'_>, context: &str) {
    match expected {
        Outcome::Ok(stdout) => {
            assert_eq!(observed.status, 0, "{context}: {observed:?}");
            assert!(observed.diagnostic.is_empty(), "{context}: {observed:?}");
            assert_eq!(observed.stdout, stdout.as_bytes(), "{context}");
        }
        Outcome::Fault { stdout, diagnostic } => {
            assert_ne!(observed.status, 0, "{context}: expected a failure");
            assert_eq!(observed.stdout, stdout.as_bytes(), "{context}");
            for fragment in diagnostic {
                assert!(
                    observed.diagnostic.contains(fragment),
                    "{context}: expected {fragment:?}: {}",
                    observed.diagnostic,
                );
            }
        }
    }
}

pub fn equivalent(source: &str, expected: Outcome<'_>, limits: &[(&str, &str)]) {
    equivalent_policies(source, &[(expected, limits)]);
}

pub fn equivalent_canonical(source: &str, expected: Outcome<'_>, limits: &[(&str, &str)]) {
    equivalent(source, expected, limits);
}

/// Parse/prepare one immutable graph, independently verify it once, and execute
/// each resource policy with and without optimization through the prepared API.
pub fn equivalent_policies(source: &str, cases: &[PolicyCase<'_>]) {
    compare(source, &[], cases, false);
}

/// Explicit CLI qualification, including admission/introspection and agreement
/// with the in-process policy conversion. Ordinary semantic cases use equivalent.
pub fn equivalent_cli(source: &str, expected: Outcome<'_>, limits: &[(&str, &str)]) {
    equivalent_policies_cli(source, &[(expected, limits)]);
}

pub fn equivalent_policies_cli(source: &str, cases: &[PolicyCase<'_>]) {
    compare(source, &[], cases, true);
}

/// Console byte-budget qualification needs identical finite input in both hosts.
pub fn equivalent_cli_with_input(source: &str, input: &[u8], cases: &[PolicyCase<'_>]) {
    compare(source, input, cases, true);
}

fn compare(source: &str, input: &[u8], cases: &[PolicyCase<'_>], cli: bool) {
    with_semantic_stack(move || {
        let program = parser::parse(source).unwrap_or_else(|error| {
            panic!("{}", error.diagnostic("test.flx", source));
        });
        let prepared = prepare(&program, Mode::Script).unwrap_or_else(|error| {
            panic!("{}", error.diagnostic("test.flx", source));
        });
        hir::validate(prepared.hir()).expect("independent semantic fixture HIR verification");
        let fixture = cli.then(|| TempDir::with_script("flux-semantic-cli", "test.flx", source));
        if let Some(fixture) = &fixture {
            for mode in ["check", "hir"] {
                let output = script_command(fixture.path(), [mode], "test.flx")
                    .output()
                    .expect("invoke Flux admission");
                assert!(
                    output.status.success() && output.stderr.is_empty(),
                    "{mode}: {output:?}"
                );
                if mode == "check" {
                    assert!(output.stdout.is_empty(), "admission executed effects");
                } else {
                    assert!(String::from_utf8_lossy(&output.stdout).contains("HirProgram"));
                }
            }
        }
        for &(expected, limits) in cases {
            let mut first = None;
            // The independent ingress validates then calls exactly the same
            // prevalidated evaluator. The immutable graph was verified above;
            // repeat ingress agreement only in explicit CLI qualification.
            let ingresses: &[bool] = if cli { &[false, true] } else { &[false] };
            for &independent in ingresses {
                for optimize in [true, false] {
                    let policy = Policy::from_limits(optimize, limits)
                        .unwrap_or_else(|why| panic!("limits={limits:?}: {why}"));
                    let observed = observe(&prepared, source, input, independent, policy);
                    let context = format!("independent={independent}, optimize={optimize}, limits={limits:?}\n{source}");
                    assert_expected(&observed, expected, &context);
                    if let Some(first) = &first {
                        assert_eq!(&observed, first, "observable execution differs: {context}");
                    }
                    if let Some(fixture) = &fixture {
                        let mode = independent.then_some("run-hir");
                        let mut command = script_command(fixture.path(), mode, "test.flx");
                        configure_execution(&mut command, !optimize, limits);
                        let output = piped_output(&mut command, input);
                        assert_eq!(
                            output.status.code(),
                            Some(i32::from(observed.status)),
                            "{context}: {output:?}"
                        );
                        assert_eq!(output.stdout, observed.stdout, "{context}");
                        let diagnostic =
                            String::from_utf8(output.stderr).expect("UTF-8 CLI diagnostics");
                        let diagnostic = diagnostic
                            .replace(&fixture.join("test.flx").display().to_string(), "test.flx");
                        assert_eq!(diagnostic, observed.diagnostic, "{context}");
                    }
                    first.get_or_insert(observed);
                }
            }
        }
    });
}
