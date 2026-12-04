//! Suspended input, filesystem and process operations.
use super::super::{
    effects, error, exact_i128, invariant, resources, Action, CoreOp, Domain, HirProgram, Span, R,
    V,
};
use super::{optional, sequence, string};
use crate::{
    hir_eval::{io_budget::MeteredBufRead, phase_detail::host_io, value::Text},
    host_fault::{FileFault, IoFault, IoKind},
    HostCapabilities,
};
use std::{
    io::{BufRead, Read},
    path::Path,
    rc::Rc,
};

const LINE_LIMIT: usize = 1024 * 1024;
const DIRECTORY_NAMES_LIMIT: usize = 8 * 1024 * 1024;

fn read_line(input: &mut dyn BufRead) -> Result<Option<String>, FileFault> {
    const SOURCE: &str = "stdin";
    let mut raw = Vec::new();
    // One extra byte for CRLF and one for the delimiter/detection. On
    // oversize input each call consumes at most this bounded prefix.
    MeteredBufRead::new(input)
        .take((LINE_LIMIT + 2) as u64)
        .read_until(b'\n', &mut raw)
        .map_err(|e| FileFault::system(SOURCE, e, false))?;
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.last() == Some(&b'\n') {
        raw.pop();
        if raw.last() == Some(&b'\r') {
            raw.pop();
        }
    }
    if raw.len() > LINE_LIMIT {
        return Err(IoFault::details(
            IoKind::Read,
            SOURCE,
            "input line exceeds the 1 MiB byte limit".into(),
        )
        .into());
    }
    let line = String::from_utf8(raw).map_err(|_| FileFault::from(IoFault::encoding(SOURCE)))?;
    Ok(Some(line))
}

fn directory(path: &str) -> Result<Vec<String>, IoFault> {
    let mut entries =
        host_io(|| std::fs::read_dir(path)).map_err(|e| IoFault::system(path, e, false))?;
    let mut names = Vec::new();
    let mut bytes = 0usize;
    while let Some(item) = host_io(|| entries.next()) {
        let item = item.map_err(|e| IoFault::system(path, e, false))?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| IoFault::encoding(path))?;
        bytes = bytes.saturating_add(name.len());
        if names.len() >= resources::limits().max_elements || bytes > DIRECTORY_NAMES_LIMIT {
            return Err(IoFault::details(
                IoKind::Read,
                path,
                "directory listing exceeds the resource limit".into(),
            ));
        }
        names.push(name);
    }
    names.sort_unstable();
    Ok(names)
}

fn getenv(name: &str) -> Result<Option<String>, IoFault> {
    if name.is_empty() || name.contains(['=', '\0']) {
        return Err(IoFault::details(
            IoKind::Read,
            name,
            format!("invalid environment variable name {name:?}"),
        ));
    }
    match host_io(|| std::env::var(name)) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(IoFault::encoding(name)),
    }
}

pub(super) fn construct(op: CoreOp, args: &[V], span: Span) -> R<V> {
    use CoreOp::*;
    match (op, args) {
        (ReadLine | SysArgs | SysPid, []) | (FsList | FsMkdir | SysEnv, [V::String(_)]) => {
            Ok(V::Action(Rc::new(Action::Library(op, args.to_vec()))))
        }
        (FsBase, [V::String(path)]) => Ok(optional(
            Path::new(&**path)
                .file_name()
                .and_then(|name| name.to_str())
                .map(|value| string(value, span))
                .transpose()?,
        )),
        (FsJoin, [V::String(path), V::String(part)]) => {
            let path = Path::new(&**path).join(&**part);
            path.to_str()
                .ok_or_else(|| invariant(span, "joined UTF-8 paths produced a non-UTF-8 path"))
                .and_then(|value| string(value, span))
        }
        _ => Err(invariant(span, "invalid standard-library operands")),
    }
}

pub(super) fn execute(
    op: CoreOp,
    args: &[V],
    program: &HirProgram,
    stdin: &mut dyn BufRead,
    arguments: &[String],
    grants: HostCapabilities,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    // Capability refusal belongs to the observed operation, not to creating
    // the suspension. Retain each operation's checked error domain.
    let (subject, fallible) = match (op, args) {
        (ReadLine, []) => ("stdin", true),
        (FsList | FsMkdir | SysEnv, [V::String(name)]) => (&**name, true),
        (SysArgs, []) => ("args", false),
        (SysPid, []) => ("pid", false),
        _ => {
            return Err(invariant(
                span,
                "invalid suspended standard-library operation",
            ))
        }
    };
    let effect = op
        .native_host_effect()
        .ok_or_else(|| invariant(span, "missing native host effect guard"))?;
    if let Some(fault) = grants.denial(effect.guard, subject) {
        return if fallible {
            effects::on_io(program, Err(fault), span)
        } else {
            Err(error(span, fault.diagnostic))
        };
    }
    let host_text = |value: String| {
        Text::adopt(value)
            .map(V::String)
            .map_err(|why| error(span, why))
    };
    let text_option = |value: Option<String>| value.map(host_text).transpose().map(optional);
    let io_text_option = |out| match out {
        Ok(value) => effects::on_io(program, Ok(text_option(value)?), span),
        Err(fault) => effects::on_io(program, Err(fault), span),
    };
    match (op, args) {
        (ReadLine, []) => match read_line(stdin) {
            Ok(value) => io_text_option(Ok(value)),
            Err(FileFault::Io(fault)) => io_text_option(Err(fault)),
            Err(FileFault::Stop(stop)) => Err(error(span, stop.message())),
        },
        (FsList, [V::String(path)]) => match directory(path) {
            Ok(values) => effects::on_io(
                program,
                Ok(sequence(
                    values.len(),
                    values.into_iter().map(&host_text),
                    span,
                )?),
                span,
            ),
            Err(fault) => effects::on_io(program, Err(fault), span),
        },
        (FsMkdir, [V::String(path)]) => effects::on_io(
            program,
            host_io(|| std::fs::create_dir(&**path))
                .map(|()| V::Unit)
                .map_err(|e| IoFault::system(path, e, true)),
            span,
        ),
        (SysArgs, []) => sequence(
            arguments.len(),
            arguments.iter().map(|arg| string(arg, span)),
            span,
        ),
        (SysPid, []) => Ok(exact_i128(
            host_io(std::process::id).into(),
            Domain::Natural,
        )),
        (SysEnv, [V::String(name)]) => io_text_option(getenv(name)),
        _ => Err(invariant(
            span,
            "invalid suspended standard-library operation",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn line_eof_crlf_and_encoding_have_distinct_outcomes() {
        let mut input = Cursor::new(&b"one\r\n\n\xc3\xa9\nlast\r"[..]);
        for expected in ["one", "", "é", "last\r"] {
            assert_eq!(read_line(&mut input).unwrap().as_deref(), Some(expected));
        }
        assert!(matches!(read_line(&mut input), Ok(None)));
        let err = read_line(&mut Cursor::new([0xff, b'\n'])).expect_err("expected invalid UTF-8");
        assert!(matches!(err, FileFault::Io(fault)
            if fault.kind == IoKind::Encoding && fault.payload == "stdin"));
    }

    #[test]
    fn line_resource_limit_is_byte_based_and_bounded() {
        let mut data = vec![b'x'; LINE_LIMIT];
        data.extend_from_slice(b"\r\n");
        let mut input = Cursor::new(&data);
        assert!(matches!(read_line(&mut input), Ok(Some(_))));
        data.resize(LINE_LIMIT + 40, b'x');
        data[LINE_LIMIT..].fill(b'x');
        let mut input = Cursor::new(&data);
        assert!(matches!(
            read_line(&mut input),
            Err(FileFault::Io(fault)) if fault.kind == IoKind::Read
        ));
        assert_eq!(input.position() as usize, LINE_LIMIT + 2);
    }
}
