use flux_lang::{ExecutionBackend, FrameLimit, IoLimits, RuntimeOptions};

fn setting(name: &str) -> Result<Option<String>, String> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("{name} must be valid UTF-8")),
    }
}
fn number<T: std::str::FromStr>(name: &str, default: T) -> Result<T, String> {
    setting(name)?.map_or(Ok(default), |value| {
        value
            .parse()
            .map_err(|_| format!("{name} must be a positive decimal integer"))
    })
}

fn frame_limit() -> Result<FrameLimit, String> {
    let max = number("FLUX_MAX_FRAMES", FrameLimit::default().get())?;
    FrameLimit::new(max).map_err(|e| e.to_string())
}

pub(super) fn backend_selection(value: &str) -> Result<ExecutionBackend, &'static str> {
    match value {
        "default" => Ok(ExecutionBackend::Default),
        "hir" => Ok(ExecutionBackend::Hir),
        "vm" => Ok(ExecutionBackend::Vm),
        _ => Err("expected default, hir, or vm"),
    }
}

fn execution_backend(explicit: Option<ExecutionBackend>) -> Result<ExecutionBackend, String> {
    if let Some(backend) = explicit {
        return Ok(backend);
    }
    if let Some(value) = setting("FLUX_BACKEND")? {
        return backend_selection(&value).map_err(|why| format!("FLUX_BACKEND: {why}"));
    }
    if std::env::var_os("FLUX_REGISTRUM").is_some_and(|value| value == "1") {
        return Ok(ExecutionBackend::Preview);
    }
    Ok(ExecutionBackend::Default)
}

pub(super) fn execution_scope<T>(
    explicit: Option<ExecutionBackend>,
    _route: &'static str,
    run: impl FnOnce() -> T,
) -> Result<T, String> {
    fn bytes(name: &str) -> Result<Option<u64>, String> {
        setting(name)?
            .map(|value| {
                value
                    .parse()
                    .map_err(|_| format!("{name} must be a nonnegative decimal integer"))
            })
            .transpose()
    }
    let frame_limit = frame_limit()?;
    let io = IoLimits {
        max_input_bytes: bytes("FLUX_MAX_INPUT_BYTES")?,
        max_output_bytes: bytes("FLUX_MAX_OUTPUT_BYTES")?,
    };
    let backend = execution_backend(explicit)?;
    #[cfg(feature = "backend-audit")]
    let run = || flux_lang::hir_eval::with_backend_audit_route(_route, run);
    Ok(frame_limit.during(|| io.during(|| backend.during(run))))
}

pub(super) fn runtime_options() -> Result<RuntimeOptions, String> {
    let mut options = RuntimeOptions::default();
    let limits = &mut options.resources;
    limits.max_rank = number("FLUX_MAX_RANK", limits.max_rank)?;
    limits.max_elements = number("FLUX_MAX_ELEMENTS", limits.max_elements)?;
    limits.max_memory = number("FLUX_MAX_MEMORY", limits.max_memory)?;
    limits.max_work = number("FLUX_MAX_WORK", limits.max_work)?;
    limits.max_exact_bits = number("FLUX_MAX_EXACT_BITS", limits.max_exact_bits)?;
    limits.max_numeric_iterations =
        number("FLUX_MAX_NUMERIC_ITERATIONS", limits.max_numeric_iterations)?;
    limits.max_depth = number("FLUX_MAX_DEPTH", limits.max_depth)?;
    if let Some(value) = setting("FLUX_OPTIMIZE")? {
        options.optimize = match value.as_str() {
            "0" => false,
            "1" => true,
            _ => return Err("FLUX_OPTIMIZE must be 0 or 1".into()),
        };
    }
    options.validate().map_err(|e| e.to_string())?;
    Ok(options)
}
