//! Single production semantic frontend and typed HIR execution.
mod inspection;

use crate::{
    check,
    diagnostic::{Category, Diagnostic, Span},
    eval, hir, hir_eval, infer,
    parser::{Expr, MemberKind, ModuleMember, Program, Stmt, TypeAnnotation, TypeAnnotationKind},
    resolve::{self, Resolution, SymbolId},
    types::{NominalId, Prim, Row, Scheme, Type},
    Error,
};
pub use inspection::{
    inspect_session, InspectionBinding, InspectionDoc, InspectionLocation, SessionInspection,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Script,
    Inspection,
}

/// One file's parsed public surface and direct, canonical source dependencies.
#[derive(Clone, Debug)]
pub struct ModuleInput {
    pub path: PathBuf,
    pub dependencies: Vec<PathBuf>,
    pub exports: Vec<ModuleMember>,
    /// Link names of all nominal declarations owned by this module, including
    /// private declarations. Imported names do not belong here.
    pub nominal_types: Vec<String>,
}

/// A checked member of a module interface. Its symbol and nominal identity are
/// scoped to this checked linked program, not interchangeable with another
/// compilation's numeric identifiers.
#[derive(Clone, Debug)]
pub struct CheckedModuleMember {
    pub member: ModuleMember,
    pub symbol: SymbolId,
    pub scheme: Scheme,
    pub nominal: Option<NominalId>,
    pub row: Option<Row>,
    pub constructor: Option<infer::Constructor>,
    /// Checked optional array shape refinements for this exported signature.
    pub shape_signature: Option<String>,
    /// Checked, explicitly declared upper bound for the outer action returned.
    pub action_effects: Option<Vec<String>>,
    /// Whole action effect variables by one-based direct parameter position.
    /// Variable names omit the tilde; closed or unqualified exports are empty.
    pub action_effect_parameters: Vec<(usize, String)>,
}

#[derive(Clone, Debug)]
pub struct ModuleInterface {
    pub path: PathBuf,
    pub dependencies: Vec<PathBuf>,
    pub exports: Vec<CheckedModuleMember>,
}

#[derive(Debug)]
pub struct Prepared<'a> {
    hir: hir::HirProgram,
    inspection: Option<check::Inspection>,
    module_interfaces: Vec<ModuleInterface>,
    source: std::marker::PhantomData<&'a Program>,
}

impl Prepared<'_> {
    /// Borrow the independently admitted typed program.
    pub fn hir(&self) -> &hir::HirProgram {
        &self.hir
    }

    /// Borrow the exact independently admitted graph without rechecking it.
    pub fn execution_ir(&self) -> hir::ExecutionIr<'_> {
        hir::ExecutionIr::from_prepared(&self.hir)
    }

    pub fn module_interfaces(&self) -> &[ModuleInterface] {
        &self.module_interfaces
    }
    pub fn inspection(&self) -> Option<&check::Inspection> {
        self.inspection.as_ref()
    }

    /// An independently checked, explicitly declared upper bound for the
    /// known action or callable result being inspected. This is not a host
    /// grant, and does not describe the work of constructing the value.
    pub fn inspection_action_effects(&self) -> Option<Vec<String>> {
        self.inspection.as_ref()?;
        inspection::entry_action_effects(&self.hir)
    }

    /// Effect variables and their one-based parameter positions when inspection
    /// targets a checked declaration, rather than an instantiated call.
    pub fn inspection_action_effect_parameters(&self) -> Vec<(usize, String)> {
        self.inspection.as_ref().map_or_else(Vec::new, |_| {
            inspection::entry_action_effect_parameters(&self.hir)
        })
    }

    pub fn run(&self) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        self.run_with_options(crate::RuntimeOptions::default())
    }

    pub fn run_with_options(&self, options: crate::RuntimeOptions) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_options_prevalidated(&self.hir, options)
    }

    pub fn run_with_output(&self, sink: &mut dyn std::io::Write) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        self.run_with_io(&mut crate::FsInput, sink)
    }

    pub fn run_with_io(
        &self,
        input: &mut dyn crate::RuntimeInput,
        output: &mut dyn std::io::Write,
    ) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        self.run_with_host(input, &mut std::io::empty(), &[], output)
    }

    pub fn run_with_host(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
    ) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        self.run_with_host_options(
            input,
            stdin,
            arguments,
            output,
            crate::RuntimeOptions::default(),
        )
    }

    /// Execute the prepared program using explicitly granted host operations.
    pub fn run_in_host(
        &self,
        host: crate::HostEnvironment<'_>,
        options: crate::RuntimeOptions,
    ) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_admitted_in_host(self.execution_ir(), host, options, None)
    }

    /// Execute with explicit host grants and fatal host cancellation.
    pub fn run_in_host_cancellation(
        &self,
        host: crate::HostEnvironment<'_>,
        options: crate::RuntimeOptions,
        token: &crate::CancellationToken,
    ) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_admitted_in_host(self.execution_ir(), host, options, Some(token))
    }

    pub fn run_with_host_options(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
    ) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_with_host_options_prevalidated(
            &self.hir, input, stdin, arguments, output, options,
        )
    }

    /// Execute this checked program using a host cancellation token.
    /// Controlled execution uses the generic path so speculative work does
    /// not hide a signal. Completion of an in-progress host call is allowed.
    pub fn run_with_host_cancellation(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
        token: &crate::CancellationToken,
    ) -> Result<eval::Output, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_with_host_cancellation_prevalidated(
            &self.hir, input, stdin, arguments, output, options, token,
        )
    }

    /// Describe checked numerical candidates without evaluating operands.
    pub fn numerical_plan(&self) -> String {
        hir_eval::describe_numerical_plan(self.execution_ir())
    }

    /// Internal developer inspection; never selects an execution backend.
    #[doc(hidden)]
    pub fn executable_ir_summary(&self) -> Result<String, Error> {
        hir::describe_executable(self.execution_ir())
    }

    /// Run exactly once with optional checked numerical planning metrics.
    pub fn run_with_host_numerical_metrics(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
    ) -> Result<(eval::Output, crate::NumericalMetrics), Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_measured_prevalidated(&self.hir, input, stdin, arguments, output, options)
    }

    /// Opt-in architecture counters for the CLI's developer timings.
    #[doc(hidden)]
    pub fn run_with_host_execution_metrics(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
        also_numerical: bool,
    ) -> Result<
        (
            eval::Output,
            hir_eval::ExecutionMetrics,
            Option<crate::NumericalMetrics>,
        ),
        Error,
    > {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_execution_measured_prevalidated(
            &self.hir,
            input,
            stdin,
            arguments,
            output,
            options,
            also_numerical,
        )
    }

    /// Observe the actual checked runtime phases of a single execution.
    /// The two metric flags select architecture counters and numerical
    /// counters respectively; they do not control backend or optimization.
    #[doc(hidden)]
    pub fn run_with_host_phase_metrics(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
        metrics: (bool, bool),
    ) -> Result<(eval::Output, hir_eval::RuntimePhaseReport), Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_phase_measured_prevalidated(
            &self.hir, input, stdin, arguments, output, options, metrics,
        )
    }

    /// Observe v2 execution cost subdivisions, without replaying any effects.
    #[doc(hidden)]
    pub fn run_with_host_phase_detail(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
        metrics: (bool, bool),
    ) -> Result<(eval::Output, hir_eval::RuntimePhaseReport), Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_phase_detail_prevalidated(
            &self.hir, input, stdin, arguments, output, options, metrics,
        )
    }

    /// Run exactly once and report whole-run tracked resources on success.
    pub fn run_with_host_resource_metrics(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
    ) -> Result<(eval::Output, crate::ResourceMetrics), Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::run_profiled_prevalidated(&self.hir, input, stdin, arguments, output, options)
    }

    pub fn view_with_host(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
    ) -> Result<eval::ReplOutput, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        self.view_with_host_options(
            input,
            stdin,
            arguments,
            output,
            crate::RuntimeOptions::default(),
        )
    }

    pub fn view_with_host_options(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
    ) -> Result<eval::ReplOutput, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::view_with_host_options_prevalidated(
            &self.hir, input, stdin, arguments, output, options,
        )
    }

    pub fn view_with_output(
        &self,
        sink: &mut dyn std::io::Write,
    ) -> Result<eval::ReplOutput, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        self.view_with_host(&mut crate::FsInput, &mut std::io::empty(), &[], sink)
    }

    /// Evaluate once and render a bounded, structured value preview.
    pub fn view_presented_with_host_options(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
        presentation: hir_eval::PresentationOptions,
    ) -> Result<hir_eval::PresentedOutput, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::view_presented_with_host_options_prevalidated(
            &self.hir,
            input,
            stdin,
            arguments,
            output,
            options,
            presentation,
        )
    }

    /// Profile evaluation and rendering separately, using the same
    /// value text as `view`.
    pub fn view_timed_with_host_options(
        &self,
        input: &mut dyn crate::RuntimeInput,
        stdin: &mut dyn std::io::BufRead,
        arguments: &[String],
        output: &mut dyn std::io::Write,
        options: crate::RuntimeOptions,
    ) -> Result<hir_eval::PresentedOutput, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::view_timed_with_host_options_prevalidated(
            &self.hir, input, stdin, arguments, output, options,
        )
    }

    pub fn view(&self) -> Result<eval::ReplOutput, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        self.view_with_options(crate::RuntimeOptions::default())
    }

    pub fn view_with_options(
        &self,
        options: crate::RuntimeOptions,
    ) -> Result<eval::ReplOutput, Error> {
        #[cfg(feature = "backend-audit")]
        let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Prepared);
        hir_eval::view_options_prevalidated(&self.hir, options)
    }
}

/// Source-facing diagnostics never expose the parser's unspellable linkage names.
pub(crate) fn public_text(mut text: &str) -> String {
    if !text.contains('\0') {
        return text.to_owned();
    }
    let mut displayed = String::with_capacity(text.len());
    while let Some((plain, linked)) = text.split_once('\0') {
        displayed.push_str(plain);
        let Some((tag, rest)) = linked.split_once(':') else {
            displayed.push_str(linked);
            return displayed;
        };
        if tag.len() % 2 == 0 && tag.bytes().all(|b| b.is_ascii_hexdigit()) {
            let decoded = (0..tag.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&tag[i..i + 2], 16))
                .collect::<Result<Vec<_>, _>>();
            if let Ok(bytes) = decoded {
                let path = String::from_utf8_lossy(&bytes);
                if let Some(stem) = std::path::Path::new(path.as_ref()).file_stem() {
                    displayed.push_str(&stem.to_string_lossy());
                    displayed.push('.');
                }
            }
        }
        text = rest;
    }
    displayed.push_str(text);
    displayed
}
fn issue(category: Category, offset: usize, message: impl Into<String>) -> Error {
    Diagnostic::new(category, Span::at(offset), public_text(&message.into())).into_error()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    pub resolution: Duration,
    pub inference: Duration,
    pub elaboration: Duration,
}

pub fn prepare(program: &Program, mode: Mode) -> Result<Prepared<'_>, Error> {
    prepare_timed(program, mode, &mut Timings::default())
}

/// Resolves, checks and lowers exactly once. Unsupported operations are diagnostics.
pub fn prepare_timed<'a>(
    program: &'a Program,
    mode: Mode,
    timing: &mut Timings,
) -> Result<Prepared<'a>, Error> {
    prepare_modules_timed(program, mode, &[], timing)
}
pub fn prepare_modules<'a>(
    program: &'a Program,
    mode: Mode,
    modules: &[ModuleInput],
) -> Result<Prepared<'a>, Error> {
    prepare_modules_timed(program, mode, modules, &mut Timings::default())
}
pub fn check_module_interfaces(
    program: &Program,
    modules: &[ModuleInput],
) -> Result<Vec<ModuleInterface>, Error> {
    let mut timings = Timings::default();
    let (resolution, inferred) = resolve_and_infer(program, &mut timings)?;
    if !inferred.effect_contracts.is_empty() {
        // Publishing a closed bound requires admission of the linked body,
        // not merely its erased Action type from type inference.
        return prepare_checked(
            program,
            Mode::Inspection,
            modules,
            &mut timings,
            &resolution,
            &inferred,
        )
        .map(|prepared| prepared.module_interfaces);
    }
    checked_interfaces(program, modules, &resolution, &inferred)
}
pub fn prepare_modules_timed<'a>(
    program: &'a Program,
    mode: Mode,
    modules: &[ModuleInput],
    timing: &mut Timings,
) -> Result<Prepared<'a>, Error> {
    let (names, inferred) = resolve_and_infer(program, timing)?;
    prepare_checked(program, mode, modules, timing, &names, &inferred)
}

fn prepare_checked<'a>(
    program: &'a Program,
    mode: Mode,
    modules: &[ModuleInput],
    timing: &mut Timings,
    names: &Resolution,
    inferred: &infer::InferResult,
) -> Result<Prepared<'a>, Error> {
    let module_interfaces = checked_interfaces(program, modules, names, inferred)?;
    let entry_type = program.entry.as_ref().and_then(|e| inferred.type_of(e));
    let result_type = entry_type.map(|t| match t {
        Type::Action(result) => result.as_ref(),
        other => other,
    });
    let entry_start = program.entry_start.unwrap_or(0);
    if let (Mode::Script, Some(t)) = (mode, result_type) {
        let contextual_status = matches!(
            (&program.entry, t),
            (Some(Expr::Action(_, Some(tail))), Type::Prim(Prim::Z))
                if matches!(tail.as_ref(), Expr::Int(value) if *value >= 0)
                   || matches!(tail.as_ref(), Expr::Num(raw) if raw.bytes().all(|b| b.is_ascii_digit()))
        );
        let valid_result = matches!(t, Type::Result(ok, _) if matches!(ok.as_ref(), Type::Prim(Prim::Unit | Prim::N)));
        if !matches!(t, Type::Prim(Prim::Unit | Prim::N)) && !contextual_status && !valid_result {
            return Err(issue(
                Category::Type,
                entry_start,
                format!("entry must yield (), n, ()^e or n^e, found {t}"),
            ));
        }
    }
    let inspection = result_type.map(|t| check::Inspection {
        type_name: public_text(&t.to_string()),
        schema: match t {
            Type::Table(row) => {
                let record = match row.as_ref() {
                    Type::Record(record) => Some(record.clone()),
                    _ => inferred.instantiated_schema(row),
                };
                Some(public_text(&record.map_or_else(
                    || row.to_string(),
                    |record| {
                        format!(
                            ".{{ {} }}",
                            record
                                .fields
                                .iter()
                                .map(|(n, t)| format!("{n}:{t}"))
                                .collect::<Vec<_>>()
                                .join("; ")
                        )
                    },
                )))
            }
            _ => None,
        },
    });
    let start = Instant::now();
    let lowered = hir::lower_live(program, inferred, names)
        .map_err(|boundary| {
            Diagnostic::new(
                if boundary.is_migration() {
                    Category::MigrationBoundary
                } else {
                    Category::InvalidHir
                },
                boundary.span,
                public_text(&boundary.message),
            )
            .into_error()
        })
        .and_then(|hir| {
            hir::validate(&hir)?;
            Ok(hir)
        });
    timing.elaboration = start.elapsed();
    Ok(Prepared {
        hir: lowered?,
        inspection,
        module_interfaces,
        source: std::marker::PhantomData,
    })
}

fn resolve_and_infer(
    program: &Program,
    timing: &mut Timings,
) -> Result<(Resolution, infer::InferResult), Error> {
    let start = Instant::now();
    let names = resolve::resolve_live(program).map_err(|error| {
        let message = public_text(&error.message);
        error.with_category(Category::Resolution, message)
    })?;
    timing.resolution = start.elapsed();
    let start = Instant::now();
    let inference = infer::infer_live(program, &names);
    timing.inference = start.elapsed();
    let inferred = match inference {
        Ok(value) => value,
        Err(failure) => {
            let category = match failure.kind {
                infer::InferErrorKind::Unsupported => Category::MigrationBoundary,
                infer::InferErrorKind::IncompatibleError => Category::IncompatibleError,
                infer::InferErrorKind::ResultNeedsHandling => Category::ResultNeedsHandling,
                _ => Category::Type,
            };
            let mut diagnostic = Diagnostic::new(
                category,
                Span::new(failure.start, failure.end),
                public_text(&failure.message),
            );
            diagnostic.expected = failure.expected.as_deref().map(public_text);
            diagnostic.actual = failure.actual.as_deref().map(public_text);
            diagnostic.constraint = failure.constraint.as_deref().map(public_text);
            diagnostic.suggestion = match category {
                Category::IncompatibleError => {
                    Some("recover and convert the error explicitly before propagating".into())
                }
                Category::ResultNeedsHandling => {
                    Some("use ^= to recover or ^? inside a fallible boundary".into())
                }
                _ => None,
            };
            return Err(diagnostic.into_error());
        }
    };
    Ok((names, inferred))
}
type ConstructorSlots<'a> = HashMap<&'a str, &'a std::collections::BTreeSet<usize>>;

fn annotated(t: &TypeAnnotation, constructors: &ConstructorSlots<'_>) -> bool {
    use TypeAnnotationKind::*;
    let complete = |t: &TypeAnnotation| annotated(t, constructors);
    match &t.kind {
        Hole => false,
        Optional(t)
        | Action(t)
        | EffectAction(_, t)
        | EffectComposedAction(_, t)
        | ComposedAction(t)
        | Table(t)
        | Sequence(t)
        | ShapedArray(t, _)
        | ConstructorApply(_, t) => complete(t),
        Result(a, b) | Dictionary(a, b) => complete(a) && complete(b),
        Function(xs, out) => xs.iter().all(complete) && complete(out),
        PositionalTable(xs) | Tuple(xs) => xs.iter().all(complete),
        NamedApply(name, args) => args.iter().enumerate().all(|(i, arg)| {
            if constructors
                .get(name.as_str())
                .is_some_and(|slots| slots.contains(&i))
            {
                matches!(arg.kind, Variable(_))
                    || matches!(&arg.kind, Optional(item) | Action(item) | Sequence(item)
                        if matches!(item.kind, Hole))
            } else {
                complete(arg)
            }
        }),
        Record(fields) | OpenRecord(fields, _) => fields.iter().all(|(_, t)| complete(t)),
        Primitive(_) | Named(_) | Variable(_) => true,
    }
}
fn private_nominal<'a>(ty: &'a Type, private: &HashSet<&str>) -> Option<&'a NominalId> {
    ty.find_map(|t| match t {
        Type::Nominal(id) | Type::Applied(id, _) if private.contains(id.name.as_str()) => Some(id),
        Type::Constructor(head) => {
            let id = match head.as_ref() {
                crate::types::ConstructorHead::Named(id) => id,
                crate::types::ConstructorHead::NamedFixed(head) => &head.owner,
                _ => return None,
            };
            private.contains(id.name.as_str()).then_some(id)
        }
        _ => None,
    })
}
fn checked_interfaces(
    program: &Program,
    modules: &[ModuleInput],
    names: &Resolution,
    inferred: &infer::InferResult,
) -> Result<Vec<ModuleInterface>, Error> {
    if modules.is_empty() {
        return Ok(vec![]);
    }
    let constructors: ConstructorSlots<'_> = inferred
        .nominal_constructor_positions
        .iter()
        .map(|(owner, slots)| (owner.name.as_str(), slots))
        .collect();
    let complete = |annotation: &TypeAnnotation| annotated(annotation, &constructors);
    let requested = modules
        .iter()
        .flat_map(|m| m.exports.iter().map(|e| e.linked.as_str()))
        .collect::<HashSet<_>>();
    let mut available = HashMap::with_capacity(requested.len());
    let declarations = if requested.is_empty() {
        &[][..]
    } else {
        program.defs.as_slice()
    };
    for stmt in declarations {
        if let Some(id) = names.declaration(stmt) {
            let (name, kind, explicit) = match stmt {
                Stmt::Def {
                    name,
                    params,
                    param_types,
                    result_type,
                    ..
                } => {
                    let kind = if params.is_empty() {
                        MemberKind::Value
                    } else {
                        MemberKind::Callable(params.len())
                    };
                    let explicit = result_type.as_ref().is_some_and(complete)
                        && params.len() == param_types.len()
                        && param_types.iter().all(|t| t.as_ref().is_some_and(complete));
                    (name, kind, explicit)
                }
                Stmt::Schema { name, fields, .. } => (
                    name,
                    MemberKind::Record,
                    fields.iter().all(|(_, t)| complete(t)),
                ),
                Stmt::Sum { name, variants, .. } => {
                    for variant in variants
                        .iter()
                        .filter(|v| requested.contains(v.name.as_str()))
                    {
                        if let Some(id) = names.variant(variant) {
                            available.insert(
                                variant.name.as_str(),
                                (
                                    id,
                                    MemberKind::Constructor(variant.payload.len()),
                                    variant.payload.iter().all(complete),
                                ),
                            );
                        }
                    }
                    (name, MemberKind::Sum, true)
                }
                Stmt::Effect { .. } => continue,
            };
            if requested.contains(name.as_str()) {
                available.insert(name.as_str(), (id, kind, explicit));
            }
        }
    }
    let mut paths = HashSet::new();
    let mut interfaces = Vec::with_capacity(modules.len());
    for module in modules {
        if !paths.insert(&module.path) {
            return Err(issue(
                Category::Resolution,
                0,
                format!("duplicate module interface for {}", module.path.display()),
            ));
        }
        let visible_nominal = module
            .exports
            .iter()
            .filter(|m| matches!(m.kind, MemberKind::Record | MemberKind::Sum))
            .map(|m| m.linked.as_str())
            .collect::<HashSet<_>>();
        let private = module
            .nominal_types
            .iter()
            .map(String::as_str)
            .filter(|name| !visible_nominal.contains(name))
            .collect::<HashSet<_>>();
        let mut surface = HashSet::new();
        let mut exports = Vec::with_capacity(module.exports.len());
        for m in &module.exports {
            let (symbol, kind, explicit) = available.get(m.linked.as_str()).ok_or_else(|| {
                issue(
                    Category::Resolution,
                    0,
                    format!(
                        "{}: declared export {} has no linked declaration",
                        module.path.display(),
                        m.name
                    ),
                )
            })?;
            let start = names.symbol(*symbol).start;
            if !surface.insert(&m.name) {
                return Err(issue(
                    Category::Resolution,
                    start,
                    format!("duplicate interface export {}", m.name),
                ));
            }
            if *kind != m.kind {
                return Err(issue(
                    Category::Type,
                    start,
                    format!(
                        "export {} has a different declaration kind or callable arity",
                        m.name
                    ),
                ));
            }
            if !explicit {
                return Err(issue(
                    Category::Type,
                    start,
                    format!("export {} requires a complete explicit signature", m.name),
                ));
            }
            let scheme = inferred.binding_type(*symbol).cloned().ok_or_else(|| {
                issue(
                    Category::Type,
                    start,
                    format!("export {} has no checked type scheme", m.name),
                )
            })?;
            let constructor = inferred.constructor(*symbol).cloned();
            let nominal = match m.kind {
                MemberKind::Record | MemberKind::Sum => match &scheme.ty {
                    Type::Nominal(n) | Type::Applied(n, _) => Some(n.clone()),
                    _ => None,
                },
                MemberKind::Constructor(_) => constructor.as_ref().map(|c| c.owner.clone()),
                _ => None,
            };
            let row = if matches!(m.kind, MemberKind::Record) {
                inferred.instantiated_schema(&scheme.ty)
            } else {
                None
            };
            let hidden = private_nominal(&scheme.ty, &private).or_else(|| {
                row.as_ref().and_then(|r| {
                    r.fields
                        .iter()
                        .find_map(|(_, t)| private_nominal(t, &private))
                })
            });
            if let Some(id) = hidden {
                return Err(issue(Category::Type,start,format!(
                    "export {} exposes private nominal type {}; export that type or change the signature",
                    m.name,id.name
                )));
            }
            exports.push(CheckedModuleMember {
                member: m.clone(),
                symbol: *symbol,
                scheme,
                nominal,
                row,
                constructor,
                shape_signature: inferred.shape_signature(*symbol).map(public_text),
                action_effects: inferred
                    .effect_contracts
                    .get(symbol)
                    .map(|row| row.labels()),
                action_effect_parameters: inferred
                    .effect_contracts
                    .get(symbol)
                    .map_or_else(Vec::new, |row| row.parameter_rows()),
            });
        }
        interfaces.push(ModuleInterface {
            path: module.path.clone(),
            dependencies: module.dependencies.clone(),
            exports,
        });
    }
    Ok(interfaces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    fn member(name: &str, kind: MemberKind) -> ModuleMember {
        ModuleMember {
            name: name.into(),
            linked: name.into(),
            kind,
            unary_callback_slots: 0,
        }
    }
    fn input(exports: Vec<ModuleMember>, nominal_types: &[&str]) -> ModuleInput {
        ModuleInput {
            path: PathBuf::from("/fixture/ledger.flx"),
            dependencies: vec![PathBuf::from("/fixture/other.flx")],
            exports,
            nominal_types: nominal_types.iter().map(|n| (*n).into()).collect(),
        }
    }

    #[test]
    fn module_interfaces_use_resolved_symbols_and_checked_schemes() {
        let p = parser::parse(
            r#"
row ::
    value:z
issue ::
    | bad row
poly(x:~a):~a := x
callback:z->z := &poly
hidden := 7
"#,
        )
        .unwrap();
        let metadata = input(
            vec![
                member("row", MemberKind::Record),
                member("issue", MemberKind::Sum),
                member("bad", MemberKind::Constructor(1)),
                member("poly", MemberKind::Callable(1)),
                member("callback", MemberKind::Value),
            ],
            &["row", "issue"],
        );
        let checked = prepare_modules(&p, Mode::Script, std::slice::from_ref(&metadata)).unwrap();
        let public = checked.module_interfaces().first().unwrap();
        assert_eq!(public.path, metadata.path);
        assert_eq!(public.dependencies, metadata.dependencies);
        assert_eq!(public.exports.len(), 5);
        let row = public.exports[0].row.as_ref().unwrap();
        assert_eq!(row.fields[0], ("value".into(), Type::Prim(Prim::Z)));
        let constructor = public.exports[2].constructor.as_ref().unwrap();
        assert_eq!(Some(&constructor.owner), public.exports[1].nominal.as_ref());
        assert_eq!(
            constructor.payload,
            [Type::Nominal(public.exports[0].nominal.clone().unwrap())]
        );
        assert_eq!(public.exports[3].scheme.vars.len(), 1);
        assert_eq!(public.exports[4].member.kind, MemberKind::Value);
        assert!(matches!(public.exports[4].scheme.ty, Type::Fun(..)));
    }

    #[test]
    fn rejects_export_with_private_nominal_in_signature_or_record_layout() {
        for (src, public) in [
            (
                "hidden ::\n    v:z\nmake(x:z):hidden := hidden { v:=x }\n",
                member("make", MemberKind::Callable(1)),
            ),
            (
                "hidden ::\n    v:z\ncontainer ::\n    child:hidden\n",
                member("container", MemberKind::Record),
            ),
        ] {
            let p = parser::parse(src).unwrap();
            let meta = input(vec![public], &["hidden", "container"]);
            let e = check_module_interfaces(&p, &[meta]).unwrap_err();
            assert!(e.message.contains("private nominal type hidden"), "{e:?}");
        }
    }

    #[test]
    fn permits_signatures_over_imported_public_type_without_reexport() {
        let p = parser::parse("upstream ::\n    n:z\nlocal(x:upstream):z := .n x\n").unwrap();
        let mut a = input(vec![member("upstream", MemberKind::Record)], &["upstream"]);
        a.path = PathBuf::from("/fixture/other.flx");
        a.dependencies.clear();
        let b = input(vec![member("local", MemberKind::Callable(1))], &[]);
        let result = check_module_interfaces(&p, &[a, b]).unwrap();
        let upstream = result[0].exports[0].nominal.as_ref().unwrap();
        assert_eq!(result[1].exports.len(), 1);
        assert_eq!(
            result[1].exports[0].scheme.ty,
            Type::Fun(
                Box::new(Type::Nominal(upstream.clone())),
                Box::new(Type::Prim(Prim::Z))
            )
        );
    }
}
