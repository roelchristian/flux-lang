//! Shared contracts for checked, parser-generated text operations.
use crate::types::{Prim, Type};

/// The NUL prefix cannot be authored as a Flux callable name.
pub(crate) const RENDER_SCALAR: &str = "\0textus.scalar";

pub(crate) fn scalar(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Prim(
            Prim::N
                | Prim::Z
                | Prim::Q
                | Prim::D
                | Prim::R
                | Prim::B
                | Prim::S
                | Prim::C
                | Prim::Unit
                | Prim::Cx
        )
    )
}

/// The options operand is a checked, compiler-authored string literal.
pub(crate) const RENDER_FORMAT: &str = "\0textus.format";
pub(crate) const MAX_FORMAT_WIDTH: usize = 4096;
pub(crate) const MAX_FORMAT_PRECISION: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FormatOptions {
    pub(crate) alignment: Alignment,
    pub(crate) width: usize,
    pub(crate) precision: Option<usize>,
}

/// Formats have no dynamic width/precision. Count width in Unicode scalars,
/// not terminal columns. A precision without a width is written `.N`.
pub(crate) fn parse_options(mut source: &str) -> Result<FormatOptions, &'static str> {
    let alignment = match source.as_bytes().first() {
        Some(b'<') => Alignment::Left,
        Some(b'^') => Alignment::Center,
        _ => Alignment::Right,
    };
    if matches!(source.as_bytes().first(), Some(b'<' | b'^' | b'>')) {
        source = &source[1..];
        if source.starts_with('.') || source.is_empty() {
            return Err("format alignment requires a decimal width");
        }
    }
    let (width, precision) = match source.split_once('.') {
        Some((width, precision)) => (
            width,
            Some(bounded_decimal(
                precision,
                MAX_FORMAT_PRECISION,
                "format precision must be an integer from 0 to 1024",
            )?),
        ),
        None => (source, None),
    };
    if width.is_empty() && precision.is_none() {
        return Err("expected a format width or precision");
    }
    let width = if width.is_empty() {
        0
    } else {
        bounded_decimal(
            width,
            MAX_FORMAT_WIDTH,
            "format width must be an integer from 0 to 4096",
        )?
    };
    Ok(FormatOptions {
        alignment,
        width,
        precision,
    })
}

fn bounded_decimal(
    text: &str,
    maximum: usize,
    diagnostic: &'static str,
) -> Result<usize, &'static str> {
    if text.is_empty() || text.len() > 4 {
        return Err(diagnostic);
    }
    let mut count = 0;
    for byte in text.bytes() {
        if !byte.is_ascii_digit() {
            return Err(diagnostic);
        }
        // Each intermediate product is at most ten times the small maximum.
        count = count * 10 + usize::from(byte - b'0');
        if count > maximum {
            return Err(diagnostic);
        }
    }
    Ok(count)
}

pub(crate) fn supports_precision(ty: &Type) -> bool {
    matches!(ty, Type::Prim(Prim::S | Prim::R))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_and_precision_are_fixed_nonnegative_bounded_ascii_operands() {
        assert_eq!(
            parse_options("^4096.1024").unwrap(),
            FormatOptions {
                alignment: Alignment::Center,
                width: 4096,
                precision: Some(1024)
            }
        );
        assert_eq!(parse_options(".0").unwrap().precision, Some(0));
        for source in [
            "", "^", "<.3", "-1", "^4097", ".1025", "3.-1", "3.1.2", "٣", "3 ",
        ] {
            assert!(parse_options(source).is_err(), "accepted {source:?}");
        }
    }
}
