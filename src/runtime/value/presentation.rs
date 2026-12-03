//! Bounded, read-only presentations for interactive inspection.
//! Ordinary script output and the unbounded inspection API do not use this renderer.
use super::{Table, V};
use crate::hir::TableSchema;
#[cfg(test)]
use crate::hir_eval::resources::SharedValues;
use crate::hir_eval::Wide;
use num_traits::Signed;
use std::fmt::{self, Write};
use unicode_width::UnicodeWidthChar;

/// Limits for a structured value preview. None of these change the value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PresentationOptions {
    /// Maximum display columns on one line.
    pub width: usize,
    /// Maximum UTF-8 bytes in the rendered value.
    pub max_bytes: usize,
    /// Maximum nesting depth to expand.
    pub max_depth: usize,
    /// Maximum items per sequence, tuple, record, dictionary, or variant.
    pub max_items: usize,
    /// Maximum table body rows.
    pub max_rows: usize,
    /// Maximum visible table columns.
    pub max_columns: usize,
    /// Maximum logical dense array cells to inspect.
    pub max_cells: usize,
    /// Maximum display columns per table cell.
    pub cell_width: usize,
    /// Escape non-ASCII data and use ASCII separators and omission markers.
    pub ascii: bool,
    /// Approximate significant digits, clamped to 1–17. None uses round-trip
    /// precision. Exact domains are never rounded by this setting.
    pub precision: Option<usize>,
    /// Observe peak live tracked payload bytes during evaluation.
    pub profile: bool,
}

impl Default for PresentationOptions {
    fn default() -> Self {
        Self {
            width: 80,
            max_bytes: 64 * 1024,
            max_depth: 8,
            max_items: 32,
            max_rows: 20,
            max_columns: 12,
            max_cells: 100,
            cell_width: 32,
            ascii: false,
            precision: None,
            profile: false,
        }
    }
}

impl PresentationOptions {
    fn bounded(self) -> Self {
        Self {
            width: self.width.min(4096),
            max_bytes: self.max_bytes.min(1024 * 1024),
            max_depth: self.max_depth.min(32),
            max_items: self.max_items.min(1024),
            max_rows: self.max_rows.min(1024),
            max_columns: self.max_columns.min(128),
            max_cells: self.max_cells.min(4096),
            cell_width: self.cell_width.clamp(1, 4096),
            precision: self.precision.map(|n| n.clamp(1, 17)),
            ..self
        }
    }

    fn ellipsis(self) -> &'static str {
        if self.ascii {
            "..."
        } else {
            "…"
        }
    }

    fn separator(self) -> &'static str {
        if self.ascii {
            " | "
        } else {
            " │ "
        }
    }
}

// Use Unicode's non-CJK width consistently for budgeting and cell alignment.
fn columns(ch: char) -> usize {
    ch.width().unwrap_or(0)
}

fn unsafe_scalar(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
}

struct Buffer {
    text: String,
    used_cols: usize,
    options: PresentationOptions,
    clipped: bool,
    marker: &'static str,
    marker_width: usize,
    // Furthest complete write boundary with room for the omission marker.
    // A numeric atom and a rendered table cell only contribute their end.
    marker_at: usize,
}

impl Buffer {
    fn new(options: PresentationOptions) -> Self {
        let mut marker = options.ellipsis();
        let mut marker_width = marker.chars().map(columns).sum();
        if options.width == 0 || options.max_bytes == 0 {
            marker = "";
            marker_width = 0;
        } else if marker.len() > options.max_bytes || marker_width > options.width {
            marker = ".";
            marker_width = 1;
        }
        Self {
            text: String::new(),
            used_cols: 0,
            options,
            clipped: false,
            marker,
            marker_width,
            marker_at: 0,
        }
    }

    fn remaining_bytes(&self) -> usize {
        self.options.max_bytes - self.text.len()
    }

    fn remaining_cols(&self) -> usize {
        self.options.width - self.used_cols
    }

    fn stop(&mut self) -> fmt::Result {
        self.clipped = true;
        Err(fmt::Error)
    }

    fn remember_marker_boundary(&mut self) {
        if self.marker.len() <= self.remaining_bytes() && self.marker_width <= self.remaining_cols()
        {
            self.marker_at = self.text.len();
        }
    }

    fn atom(&mut self, text: &str) -> fmt::Result {
        // Numbers and table cells are either visible as already rendered or
        // omitted altogether; clipping must never invent a new numeric value.
        debug_assert!(!text.contains('\n'));
        let cols = text.chars().map(columns).sum::<usize>();
        if text.len() > self.remaining_bytes() || cols > self.remaining_cols() {
            return self.stop();
        }
        self.text.push_str(text);
        self.used_cols += cols;
        self.remember_marker_boundary();
        Ok(())
    }

    fn finish(mut self) -> String {
        if self.clipped {
            self.text.truncate(self.marker_at);
            self.text.push_str(self.marker);
        }
        self.text
    }
}

impl Write for Buffer {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for ch in text.chars() {
            self.write_char(ch)?;
        }
        Ok(())
    }

    fn write_char(&mut self, ch: char) -> fmt::Result {
        let cols = if ch == '\n' { 0 } else { columns(ch) };
        if ch.len_utf8() > self.remaining_bytes() || cols > self.remaining_cols() {
            return self.stop();
        }
        self.text.push(ch);
        self.used_cols = if ch == '\n' { 0 } else { self.used_cols + cols };
        self.remember_marker_boundary();
        Ok(())
    }
}

struct Presenter {
    output: Buffer,
    inline: bool,
}

impl Presenter {
    fn options(&self) -> PresentationOptions {
        self.output.options
    }

    fn escaped(&mut self, text: &str, quote: Option<char>) -> fmt::Result {
        if let Some(q) = quote {
            self.output.write_char(q)?;
        }
        for ch in text.chars() {
            match ch {
                '\n' => self.output.atom("\\n")?,
                '\r' => self.output.atom("\\r")?,
                '\t' => self.output.atom("\\t")?,
                '\0' => self.output.atom("\\0")?,
                '\\' => self.output.atom("\\\\")?,
                '"' if quote == Some('"') => self.output.atom("\\\"")?,
                '\'' if quote == Some('\'') => self.output.atom("\\'")?,
                ch if unsafe_scalar(ch) || (self.options().ascii && !ch.is_ascii()) => {
                    self.output.atom(&ch.escape_unicode().to_string())?;
                }
                ch => self.output.write_char(ch)?,
            }
        }
        if let Some(q) = quote {
            self.output.write_char(q)?;
        }
        Ok(())
    }

    fn omission(&mut self, hidden: usize, what: &str) -> fmt::Result {
        write!(
            self.output,
            "{} (+{hidden} {what})",
            self.options().ellipsis()
        )
    }

    fn collection(
        &mut self,
        len: usize,
        (open, sep, close): (&str, &str, &str),
        mut item: impl FnMut(&mut Self, usize) -> fmt::Result,
    ) -> fmt::Result {
        self.output.write_str(open)?;
        let shown = len.min(self.options().max_items);
        for i in 0..shown {
            if i != 0 {
                self.output.write_str(sep)?;
            }
            item(self, i)?;
        }
        if shown < len {
            if shown > 0 {
                self.output.write_str(sep)?;
            }
            self.omission(len - shown, "items")?;
        }
        self.output.write_str(close)
    }

    fn number(&mut self, n: f64) -> fmt::Result {
        if let Some(digits) = self.options().precision {
            self.output
                .atom(&format!("{n:.places$e}", places = digits - 1))
        } else {
            self.output.atom(&format!("{n:?}"))
        }
    }

    fn wide(&mut self, n: &Wide) -> fmt::Result {
        // Avoid asking BigInt::Display to allocate arbitrarily many digits
        // for a scalar that is already known not to fit this preview.
        fn digits(bits: u64) -> u64 {
            // ceil(log10(2) * bits), with a conservative rational constant.
            ((u128::from(bits) * 30_103).div_ceil(100_000) as u64).max(1)
        }
        let width = match n {
            Wide::Exact { ratio, .. } => {
                let num = ratio.numer();
                let mut len = digits(num.bits()) + u64::from(num.is_negative());
                if !ratio.is_integer() {
                    len += 1 + digits(ratio.denom().bits());
                }
                len
            }
            Wide::Decimal(d) => {
                let scale = u64::from(d.scale());
                digits(d.storage_bits()).max(scale + 1)
                    + u64::from(scale != 0)
                    + u64::from(d.is_negative())
            }
        };
        // The estimate can overcount by a digit. Keep the conversion
        // bounded but test the exact rendered length for border cases.
        let room = self
            .output
            .remaining_bytes()
            .min(self.output.remaining_cols()) as u64;
        if width > room.saturating_add(4) {
            // The enclosing preview may have useful siblings. Use a local
            // omission marker instead of consuming or stopping the row.
            return self.output.write_str(self.options().ellipsis());
        }
        self.output.atom(&format!("{n}"))
    }

    fn value(&mut self, value: &V, depth: usize) -> fmt::Result {
        let options = self.options();
        if depth >= options.max_depth
            && matches!(
                value,
                V::Tuple(_)
                    | V::Sequence(_)
                    | V::Dense(_)
                    | V::Record(_)
                    | V::Table(_)
                    | V::Dict(_)
                    | V::Optional(Some(_))
                    | V::Variant(_)
                    | V::Outcome(_)
            )
        {
            return self.output.write_str(options.ellipsis());
        }
        let child = depth + 1;
        match value {
            V::Exact(n) if n.denominator() == 1 => self.output.atom(&n.numerator().to_string()),
            V::Exact(n) => self
                .output
                .atom(&format!("{}/{}", n.numerator(), n.denominator())),
            V::Wide(n) => self.wide(n.repr()),
            V::Real(n) => self.number(*n),
            V::Complex([re, im]) => {
                self.output.write_str("cx(")?;
                self.number(*re)?;
                self.output.write_str(", ")?;
                self.number(*im)?;
                self.output.write_char(')')
            }
            V::Bool(v) => self.output.atom(if *v { "1b" } else { "0b" }),
            V::String(s) => self.escaped(s, Some('"')),
            V::Char(c) => self.escaped(c.encode_utf8(&mut [0; 4]), Some('\'')),
            V::Unit => self.output.write_str("()"),
            V::Tuple(xs) => {
                self.collection(xs.len(), ("(", ", ", ")"), |p, i| p.value(&xs[i], child))
            }
            V::Sequence(xs) => {
                self.collection(xs.len(), ("[", " ", "]"), |p, i| p.value(&xs[i], child))
            }
            V::Record(fields) => self.collection(fields.len(), (".{ ", "; ", " }"), |p, i| {
                let (name, value) = fields.get(i).expect("checked record index");
                p.escaped(name, None)?;
                p.output.write_str(" := ")?;
                p.value(value, child)
            }),
            V::Dict(entries) => self.collection(entries.len(), ("#{ ", "; ", " }"), |p, i| {
                p.value(&entries[i].0, child)?;
                p.output.write_str(" : ")?;
                p.value(&entries[i].1, child)
            }),
            V::Optional(None) => self.output.write_str("?0"),
            V::Optional(Some(v)) => {
                self.output.write_str("?1 ")?;
                self.value(v, child)
            }
            V::Variant(v) => {
                self.escaped(&v.name, None)?;
                if v.fields.is_empty() {
                    return Ok(());
                }
                self.collection(v.fields.len(), (" ", " ", ""), |p, i| {
                    p.value(&v.fields[i], child)
                })
            }
            V::Outcome(result) => match result {
                Ok(v) => {
                    self.output.write_str("ok ")?;
                    self.value(v, child)
                }
                Err(f) => {
                    self.output.write_str("err ")?;
                    self.value(&f.payload, child)
                }
            },
            V::Fun(_) => self.output.write_str("<function>"),
            V::Action(_) => self.output.write_str("<action>"),
            V::ComposedAction(flavor, _) => self.output.write_str(flavor.display()),
            V::Lens(_) => self.output.write_str("<lens>"),
            V::Query(_) => self.output.write_str("<query>"),
            V::Stream(_) => self.output.write_str("<stream>"),
            V::Table(t) => self.table(t, child),
            V::Dense(d) => {
                self.output.write_str("array [")?;
                for (i, dim) in d.shape().iter().enumerate() {
                    if i != 0 {
                        self.output.write_char(' ')?;
                    }
                    write!(self.output, "{dim}")?;
                }
                write!(self.output, "] ({} cells)", d.len())?;
                if self.inline {
                    return Ok(());
                }
                let shown = d.len().min(options.max_cells);
                let row_width = match d.shape() {
                    [_, width] if *width > 0 => *width,
                    _ => shown.max(1),
                };
                if shown == 0 {
                    self.output.write_str("\n[]")?;
                }
                for start in (0..shown).step_by(row_width) {
                    self.output.write_str("\n[")?;
                    for i in start..start.saturating_add(row_width).min(shown) {
                        if i != start {
                            self.output.write_char(' ')?;
                        }
                        self.value(&d.get(i).expect("preview uses a valid logical cell"), child)?;
                    }
                    self.output.write_char(']')?;
                }
                if shown < d.len() {
                    self.output.write_char('\n')?;
                    self.omission(d.len() - shown, "cells")?;
                }
                Ok(())
            }
        }
    }

    fn table(&mut self, table: &Table, depth: usize) -> fmt::Result {
        let options = self.options();
        let width = match table.schema().as_ref() {
            TableSchema::Named(fields) => fields.len(),
            TableSchema::Positional(fields) => fields.len(),
        };
        write!(self.output, "table ({} rows, {width} columns)", table.len())?;
        if self.inline || width == 0 {
            return Ok(());
        }
        let cols = width.min(options.max_columns).min((options.width + 3) / 4);
        let rows = table.len().min(options.max_rows);
        if cols > 0 {
            let cell_width = options
                .cell_width
                .min((options.width - 3 * (cols - 1)) / cols);
            let snippet =
                |parent: PresentationOptions, render: &mut dyn FnMut(&mut Self) -> fmt::Result| {
                    let mut cell = Self {
                        output: Buffer::new(PresentationOptions {
                            width: cell_width,
                            max_bytes: parent.max_bytes.min(4 * cell_width),
                            ..parent
                        }),
                        inline: true,
                    };
                    let _ = render(&mut cell);
                    cell.output.finish()
                };
            for row in 0..=rows {
                self.output.write_char('\n')?;
                for i in 0..cols {
                    if i != 0 {
                        self.output.write_str(options.separator())?;
                    }
                    if self.output.remaining_bytes() == 0 {
                        return self.output.stop();
                    }
                    let cell = snippet(options, &mut |p| {
                        if row == 0 {
                            return match table.schema().as_ref() {
                                TableSchema::Named(names) => p.escaped(&names[i].0, None),
                                TableSchema::Positional(_) => write!(p.output, ".{}", i + 1),
                            };
                        }
                        match table.cell(row - 1, i) {
                            Some(value) => p.value(&value, depth),
                            None => p.output.write_char('-'),
                        }
                    });
                    self.output.atom(&cell)?;
                    if i + 1 < cols {
                        for _ in cell.chars().map(columns).sum::<usize>()..cell_width {
                            self.output.write_char(' ')?;
                        }
                    }
                }
            }
        }
        if cols < width {
            self.output.write_char('\n')?;
            self.omission(width - cols, "columns")?;
        }
        if rows < table.len() {
            self.output.write_char('\n')?;
            self.omission(table.len() - rows, "rows")?;
        }
        Ok(())
    }
}

pub(in crate::hir_eval) fn present(value: &V, options: PresentationOptions) -> String {
    let mut presenter = Presenter {
        output: Buffer::new(options.bounded()),
        inline: false,
    };
    let _ = presenter.value(value, 0);
    presenter.output.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::Span,
        hir_eval::{array::Dense, decimal, exact_i128, wide, Domain},
        types::{Prim, Type},
    };
    use num_bigint::BigInt;
    use num_rational::BigRational;
    use std::rc::Rc;

    fn integer(value: i128) -> V {
        exact_i128(value, Domain::Integer)
    }

    #[test]
    fn every_budget_is_utf8_safe_and_control_scalars_are_escaped() {
        let text = V::String(
            crate::hir_eval::value::Text::copy("中\u{1b}\u{202e}\r\n\t\0é\\\"😀").unwrap(),
        );
        let display = present(&text, PresentationOptions::default());
        assert_eq!(display, "\"中\\u{1b}\\u{202e}\\r\\n\\t\\0é\\\\\\\"😀\"");
        for ascii in [false, true] {
            for max_bytes in 0..40 {
                let width = (max_bytes / 3).max(1);
                let shown = present(
                    &text,
                    PresentationOptions {
                        ascii,
                        width,
                        max_bytes,
                        ..Default::default()
                    },
                );
                assert!(shown.len() <= max_bytes, "{shown:?}");
                assert!(shown.chars().map(columns).sum::<usize>() <= width);
                assert!(!shown.chars().any(unsafe_scalar));
                assert!(!ascii || shown.is_ascii());
            }
        }
    }

    #[test]
    fn dense_previews_read_logical_cells_and_omit_the_tail() {
        let span = Span::default();
        let Ok(V::Dense(dense)) =
            Dense::pack(Rc::from([2, 3]), (1..=6).map(integer).collect(), span)
        else {
            panic!("create test array");
        };
        let Ok(view) = dense.view(Rc::from([3, 2]), Rc::from([1, 3]), 0, span) else {
            panic!("create transposed test view");
        };
        assert_eq!(
            present(
                &view,
                PresentationOptions {
                    max_cells: 3,
                    ..Default::default()
                }
            ),
            "array [3 2] (6 cells)\n[1 4]\n[2]\n… (+3 cells)"
        );
        let Ok(empty) = Dense::pack(Rc::from([5, 0]), [].into(), span) else {
            panic!("create empty test array");
        };
        assert_eq!(
            present(&empty, PresentationOptions::default()),
            "array [5 0] (0 cells)\n[]"
        );
    }

    #[test]
    fn table_previews_respect_current_rows_and_visible_columns() {
        let schema = Rc::new(TableSchema::Named(vec![
            ("label".into(), Type::Prim(Prim::S)),
            ("amount".into(), Type::Prim(Prim::Z)),
            ("unseen".into(), Type::Prim(Prim::Z)),
        ]));
        let rows = ["first", "second", "third"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                V::named_record(SharedValues::from([
                    (
                        "label".into(),
                        V::String(crate::hir_eval::value::Text::copy(name).unwrap()),
                    ),
                    ("amount".into(), integer(i as i128)),
                    ("unseen".into(), integer(100 + i as i128)),
                ]))
            })
            .collect();
        let V::Table(table) = Table::from_checked_rows(rows, schema) else {
            panic!("create test table");
        };
        let V::Table(slice) = table.sliced(1, 3) else {
            panic!("create table view");
        };
        let preview = present(
            &slice.reversed(),
            PresentationOptions {
                max_rows: 1,
                max_columns: 2,
                cell_width: 10,
                ..Default::default()
            },
        );
        assert!(
            preview.starts_with("table (2 rows, 3 columns)\n"),
            "{preview}"
        );
        assert!(
            preview.contains("label") && preview.contains("amount"),
            "{preview}"
        );
        assert!(
            preview.contains("\"third\"") && !preview.contains("second"),
            "{preview}"
        );
        assert!(
            !preview.contains("unseen") && !preview.contains("102"),
            "{preview}"
        );
        assert!(
            preview.contains("(+1 rows)") && preview.contains("(+1 columns)"),
            "{preview}"
        );
    }

    #[test]
    fn only_approximate_values_change_with_precision_and_huge_exact_atoms_are_omitted() {
        let wide = |integer| {
            wide::ratio_value(BigRational::from_integer(integer), Domain::Integer).unwrap()
        };
        let values = V::Tuple(SharedValues::from([
            decimal::decimal_literal("1.23000").unwrap(),
            wide(BigInt::from(1u8) << 128_usize),
            V::Real(1.2345678901234567),
            V::Complex([-0.0, 2.34567]),
        ]));
        let display = |precision| {
            present(
                &values,
                PresentationOptions {
                    width: 160,
                    precision,
                    ..Default::default()
                },
            )
        };
        let expected_exact_prefix = "(1.23000, 340282366920938463463374607431768211456, ";
        assert!(display(None).starts_with(expected_exact_prefix));
        assert!(display(Some(4)).starts_with(expected_exact_prefix));
        assert!(display(None).contains("1.2345678901234567, cx(-0.0, 2.34567)"));
        assert!(display(Some(4)).contains("1.235e0, cx(-0.000e0, 2.346e0)"));
        assert_eq!(
            present(
                &wide(BigInt::from(1u8) << 46000_usize),
                PresentationOptions {
                    max_bytes: 32,
                    ..Default::default()
                },
            ),
            "…",
        );
    }

    #[test]
    fn clipping_after_a_full_width_exact_atom_does_not_shorten_it() {
        let digits = "12".repeat(39) + "1";
        let wide = wide::ratio_value(
            BigRational::from_integer(digits.parse().unwrap()),
            Domain::Integer,
        )
        .unwrap();
        assert_eq!(present(&wide, PresentationOptions::default()), digits);
        let tuple = V::Tuple(SharedValues::from([wide, integer(2)]));
        let show = |width, max_bytes, ascii| {
            present(
                &tuple,
                PresentationOptions {
                    width,
                    max_bytes,
                    ascii,
                    ..Default::default()
                },
            )
        };
        assert_eq!(show(80, 1000, false), "(…");
        assert_eq!(show(100, 80, false), "(…");
        assert_eq!(show(80, 1000, true), "(...");
        assert_eq!(show(81, 1000, false), format!("({digits}…"));
        assert_eq!(show(100, 1000, false), format!("({digits}, 2)"));
    }

    #[test]
    fn table_cells_are_atomic_when_the_total_byte_budget_is_exhausted() {
        let schema = Rc::new(TableSchema::Named(vec![("x".into(), Type::Prim(Prim::Z))]));
        let rows =
            [123456789, 4].map(|n| V::named_record(SharedValues::from([("x".into(), integer(n))])));
        let table = Table::from_checked_rows(rows.into(), schema);
        let prefix = "table (2 rows, 1 columns)\nx\n";
        let preview = present(
            &table,
            PresentationOptions {
                max_bytes: prefix.len() + "123456789".len(),
                ..Default::default()
            },
        );
        assert_eq!(preview, format!("{prefix}…"));
    }

    #[test]
    fn table_alignment_uses_unicode_display_width() {
        let schema = Rc::new(TableSchema::Named(vec![
            ("x".into(), Type::Prim(Prim::S)),
            ("y".into(), Type::Prim(Prim::Z)),
        ]));
        let rows = [("é", 1), ("中", 2)].map(|(name, n)| {
            V::named_record(SharedValues::from([
                (
                    "x".into(),
                    V::String(crate::hir_eval::value::Text::copy(name).unwrap()),
                ),
                ("y".into(), integer(n)),
            ]))
        });
        let preview = present(
            &Table::from_checked_rows(rows.into(), schema),
            PresentationOptions {
                cell_width: 7,
                ..Default::default()
            },
        );
        assert_eq!(
            preview,
            "table (2 rows, 2 columns)\nx       │ y\n\"é\"     │ 1\n\"中\"    │ 2"
        );
    }
}
