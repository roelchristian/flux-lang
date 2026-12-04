//! Runtime value rendering for script output and REPL inspection.
use super::{array, Table, V};
use crate::{
    hir::TableSchema,
    hir_eval::{
        cancellation, error, invariant, phase_detail,
        resources::{self, SharedValues, TrackedVec, WorkBudget},
        wide::Wide,
        NumericResult, Span, R,
    },
};
use num_traits::{One, Signed};
use std::{
    cell::Cell,
    fmt::{self, Write as _},
    rc::Rc,
};

#[cfg(test)]
#[path = "display/pondus_tests.rs"]
mod pondus_tests;

#[derive(Clone, Copy)]
enum Style {
    Output,
    Inspect,
}

pub(in crate::hir_eval) fn repr(value: &V) -> String {
    render(value, Style::Output)
}

pub(in crate::hir_eval) fn inspect(value: &V) -> String {
    render(value, Style::Inspect)
}

/// One fully admitted print payload (the caller separately accounts for LF).
/// Keep the capacity reservation alive through the actual host write.
pub(in crate::hir_eval) struct ScriptLine(TrackedVec<u8>);

impl ScriptLine {
    pub(in crate::hir_eval) fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

const OUTPUT_LIMIT: &str = "runtime output byte limit exceeded";
const OUTPUT_DEPTH: &str = "script output nesting limit exceeded";
const INCLUDED_NODES: u8 = 8;
const INCLUDED_BYTES: usize = 64;

/// Render only ordinary print output. Unlike repr, this expands at most one
/// child at a time and never produces an intermediate String per container.
pub(in crate::hir_eval) fn script_line(value: &V, maximum: usize, span: Span) -> R<ScriptLine> {
    phase_detail::render(|| script_line_inner(value, maximum, span))
}

fn script_line_inner(value: &V, maximum: usize, span: Span) -> R<ScriptLine> {
    let mut printer = Printer::new(maximum, span);
    let mut cursors = TrackedVec::<Follow>::new();
    let mut next = Some((Child::Value(value.clone()), 0));
    loop {
        if let Some((child, depth)) = next.take() {
            if depth > super::depth::NOMINAL_DEPTH_LIMIT {
                return Err(error(span, OUTPUT_DEPTH));
            }
            printer.visit()?;
            match printer.open(child)? {
                Open::Leaf => {}
                Open::Descend(child) => {
                    next = Some((Child::Value(child), depth + 1));
                    continue;
                }
                Open::Follow(cursor) => {
                    cursors
                        .try_push(Follow {
                            cursor,
                            index: 0,
                            depth,
                        })
                        .map_err(|why| error(span, why))?;
                }
            }
        }
        let Some(cursor) = cursors.last_mut() else {
            return Ok(ScriptLine(printer.bytes));
        };
        if let Some(child) = cursor.cursor.next(cursor.index, &mut printer)? {
            cursor.index += 1;
            next = Some((child, cursor.depth + 1));
        } else {
            printer.text(cursor.cursor.close())?;
            cursors.pop();
        }
    }
}

/// An internal pure text renderer. Values cannot reach the script renderer's
/// aggregate or inspection paths. Retain scratch until the tracked result
/// has been copied into its own immutable backing allocation.
pub(in crate::hir_eval) fn render_text(value: V, span: Span) -> R<V> {
    let _scratch = match &value {
        V::String(_) => return Ok(value),
        V::Wide(number) => {
            use resources::{charge_native_work, reserve, TRACKED_MEMORY_LIMIT, WORK_LIMIT};
            // Reserve native base-10 conversion's scratch separately from
            // the visible output. Decimal zero padding is charged by the
            // output writer, without allocating a digit buffer for it.
            let bits = match number.repr() {
                Wide::Exact { ratio, .. } => {
                    ratio.numer().bits().saturating_add(ratio.denom().bits())
                }
                Wide::Decimal(value) => value.storage_bits(),
            };
            let words = u128::from(bits).div_ceil(64);
            let units = usize::try_from(words.div_ceil(16) + (words * words).div_ceil(4096))
                .map_err(|_| error(span, WORK_LIMIT))?;
            charge_native_work(units).map_err(|why| error(span, why))?;
            let amount =
                usize::try_from(words * 64).map_err(|_| error(span, TRACKED_MEMORY_LIMIT))?;
            Some(reserve(amount).map_err(|why| error(span, why))?)
        }
        V::Exact(_) | V::Real(_) | V::Complex(_) | V::Bool(_) | V::Char(_) | V::Unit => None,
        _ => return Err(invariant(span, "typed text hole is not scalar")),
    };
    let rendered = script_line(&value, usize::MAX, span)?;
    let text = std::str::from_utf8(rendered.as_bytes())
        .map_err(|_| invariant(span, "scalar formatter produced non-UTF-8 bytes"))?;
    super::Text::copy(text)
        .map(V::String)
        .map_err(|why| error(span, why))
}

/// Apply a checked format option using deterministic scalar-width semantics.
pub(in crate::hir_eval) fn format_text(value: V, source: &str, span: Span) -> R<V> {
    use crate::core::textus::{self, Alignment};
    let mut options = textus::parse_options(source).map_err(|why| invariant(span, why))?;
    let rendered = match (&value, options.precision) {
        (V::Real(number), Some(precision)) => {
            // A finite binary64's integer part fits within 309 base-10
            // digits. Sign, decimal point, and requested fractional digits
            // add at most two plus the precision to the scratch ceiling.
            let mut printer = Printer::new(311 + precision, span);
            printer.format(format_args!("{number:.precision$}"))?;
            options.precision = None;
            printer.into_text()?
        }
        (V::String(text), _) => text.clone(),
        (_, None) => match render_text(value, span)? {
            V::String(text) => text,
            _ => return Err(invariant(span, "typed scalar renderer did not return text")),
        },
        (_, Some(_)) => return Err(invariant(span, "checked format precision requires s or r")),
    };
    let Some(scan_limit) = options
        .precision
        .or((options.width != 0).then_some(options.width))
    else {
        return Ok(V::String(rendered));
    };

    // Only scan the bounded prefix needed to decide padding/truncation,
    // rather than traversing an arbitrarily long existing string.
    let mut count = 0;
    let mut scanned_bytes = rendered.len();
    for (start, _) in rendered.char_indices() {
        if count == scan_limit {
            scanned_bytes = start;
            break;
        }
        count += 1;
    }
    resources::charge_native_work(resources::byte_work(scanned_bytes))
        .map_err(|why| error(span, why))?;
    let end = options.precision.map_or(rendered.len(), |_| scanned_bytes);
    let padding = options.width.saturating_sub(count);
    if padding == 0 && end == rendered.len() {
        return Ok(V::String(rendered));
    }
    let before = match options.alignment {
        Alignment::Left => 0,
        Alignment::Center => padding / 2,
        Alignment::Right => padding,
    };
    let length = end
        .checked_add(padding)
        .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?;
    resources::charge_native_work(resources::byte_work(length)).map_err(|why| error(span, why))?;
    super::Text::build(length, |out| {
        out.extend(std::iter::repeat_n(' ', before));
        out.push_str(&rendered[..end]);
        out.extend(std::iter::repeat_n(' ', padding - before));
    })
    .map(V::String)
    .map_err(|why| error(span, why))
}

type Fields = super::Record;

struct Printer {
    bytes: TrackedVec<u8>,
    maximum: usize,
    fault: Option<&'static str>,
    span: Span,
    poll: cancellation::Periodic,
    basic_visits: Cell<u8>,
    work: Option<WorkBudget>,
}

impl Printer {
    fn new(maximum: usize, span: Span) -> Self {
        Self {
            bytes: TrackedVec::new(),
            maximum,
            fault: None,
            span,
            poll: cancellation::Periodic::new(),
            basic_visits: Cell::new(INCLUDED_NODES),
            // Rendering has no host or Flux callback. Keep an alias to
            // the one active account only while this internal staging
            // printer is live, never in the returned line or host writer.
            work: resources::active_work_budget(),
        }
    }

    fn into_text(self) -> R<super::Text> {
        let text = std::str::from_utf8(&self.bytes)
            .map_err(|_| invariant(self.span, "scalar formatter produced non-UTF-8 bytes"))?;
        super::Text::copy(text).map_err(|why| error(self.span, why))
    }

    fn charge_work(&self, units: usize) -> NumericResult<()> {
        self.work.as_ref().map_or(Ok(()), |work| work.charge(units))
    }

    fn visit(&self) -> R<()> {
        self.poll.step().map_err(|why| error(self.span, why))?;
        // The print dispatch already charges its initial fixed allowance.
        let left = self.basic_visits.get();
        if left != 0 {
            self.basic_visits.set(left - 1);
            Ok(())
        } else {
            self.charge_work(1).map_err(|why| error(self.span, why))
        }
    }

    fn text(&mut self, text: &str) -> R<()> {
        self.format(format_args!("{text}"))
    }

    fn format(&mut self, args: fmt::Arguments<'_>) -> R<()> {
        self.write_fmt(args).map_err(|_| {
            error(
                self.span,
                self.fault.take().unwrap_or("script formatting failed"),
            )
        })
    }

    fn limited_append(&mut self, text: &str) -> NumericResult<()> {
        let before = self.bytes.len();
        let end = before
            .checked_add(text.len())
            .filter(|&end| end <= self.maximum)
            .ok_or(OUTPUT_LIMIT)?;
        // Account byte traversal once per quantum, not once per delimiter
        // written: Rust's formatting may present the same bytes in chunks.
        self.charge_work(
            resources::byte_work(end.saturating_sub(INCLUDED_BYTES))
                - resources::byte_work(before.saturating_sub(INCLUDED_BYTES)),
        )?;
        self.bytes.try_extend_copy(text.as_bytes(), self.maximum)
    }

    fn open(&mut self, child: Child) -> R<Open> {
        let val = match child {
            Child::Value(value) => value,
            Child::Row(table, row) => return self.open_row(table, row),
        };
        match val {
            V::Exact(n) if n.denominator() == 1 => {
                self.format(format_args!("{}", n.numerator()))?
            }
            V::Exact(n) => self.format(format_args!("{}/{}", n.numerator(), n.denominator()))?,
            V::Wide(n) => {
                self.wide_leaf(n.repr())?;
                self.format(format_args!("{n}"))?;
            }
            V::Real(n) => self.format(format_args!("{n}"))?,
            V::Complex([re, im]) => self.format(format_args!("cx({re}, {im})"))?,
            V::Bool(b) => self.text(if b { "1b" } else { "0b" })?,
            V::String(s) => self.text(s.as_ref())?,
            V::Char(c) => self.format(format_args!("{c}"))?,
            V::Unit => self.text("()")?,
            V::Tuple(xs) => {
                self.text("(")?;
                return Ok(Open::Follow(Cursor::Values(xs, ", ", ")")));
            }
            V::Dense(value) => {
                self.text("array [")?;
                for (i, n) in value.shape().iter().enumerate() {
                    if i != 0 {
                        self.text(" ")?;
                    }
                    self.format(format_args!("{n}"))?;
                }
                self.text("] [")?;
                return Ok(Open::Follow(Cursor::Dense(value)));
            }
            V::Sequence(xs) => {
                self.text("[")?;
                return Ok(Open::Follow(Cursor::Values(xs, " ", "]")));
            }
            V::Record(fields) => {
                self.text("{")?;
                return Ok(Open::Follow(Cursor::Record(fields)));
            }
            V::Table(table) => {
                self.text("#[")?;
                return Ok(Open::Follow(Cursor::Table(table)));
            }
            V::Dict(entries) => {
                self.text("#{")?;
                return Ok(Open::Follow(Cursor::Dict(entries)));
            }
            V::Optional(None) => self.text("?0")?,
            V::Optional(Some(x)) => {
                self.text("?1 ")?;
                return Ok(Open::Descend((*x).clone()));
            }
            V::Variant(variant) => {
                self.text(&variant.name)?;
                if !variant.fields.is_empty() {
                    self.text(" ")?;
                    return Ok(Open::Follow(Cursor::Values(
                        variant.fields.clone(),
                        " ",
                        "",
                    )));
                }
            }
            V::Outcome(Ok(v)) => {
                self.text("ok ")?;
                return Ok(Open::Descend((*v).clone()));
            }
            V::Outcome(Err(f)) => {
                self.text("err ")?;
                return Ok(Open::Descend((*f.payload).clone()));
            }
            V::Fun(_) => self.text("<function>")?,
            V::Action(_) => self.text("<action>")?,
            V::ComposedAction(flavor, _) => self.text(flavor.display())?,
            V::Lens(_) => self.text("<lens>")?,
            V::Query(_) => self.text("<query>")?,
            V::Stream(_) => self.text("<stream>")?,
        }
        Ok(Open::Leaf)
    }

    fn open_row(&mut self, table: Rc<Table>, row: usize) -> R<Open> {
        if table.columnar() {
            self.text(match table.schema().as_ref() {
                TableSchema::Named(_) => "{",
                TableSchema::Positional(_) => "(",
            })?;
            return Ok(Open::Follow(Cursor::Columns(table, row)));
        }
        let value = table
            .get(row)
            .ok_or_else(|| invariant(self.span, "missing script table row"))?;
        if let (V::Record(fields), TableSchema::Named(columns)) = (&value, table.schema().as_ref())
        {
            if fields.len() == columns.len() {
                let mut same = true;
                for ((label, _), (name, _)) in fields.iter().zip(columns) {
                    self.poll.step().map_err(|why| error(self.span, why))?;
                    if label != name {
                        same = false;
                        break;
                    }
                }
                if !same {
                    // Match the original fallback: reorder a complete record
                    // only, and retain source field order for a mismatched row.
                    let mut complete = true;
                    for (name, _) in columns {
                        if self.field(fields, name)?.is_none() {
                            complete = false;
                            break;
                        }
                    }
                    if complete {
                        self.text("{")?;
                        return Ok(Open::Follow(Cursor::Ordered(
                            fields.clone(),
                            table.schema().clone(),
                        )));
                    }
                }
            }
        }
        self.open(Child::Value(value))
    }

    fn field<'a>(&self, fields: &'a Fields, key: &str) -> R<Option<&'a V>> {
        for (name, value) in fields.iter() {
            self.visit()?;
            self.charge_work(resources::byte_work(name.len().min(key.len())))
                .map_err(|why| error(self.span, why))?;
            if name == key {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    fn wide_leaf(&self, wide: &Wide) -> R<()> {
        // Lower bound on base-10 length from a base-16 digit count. Avoid
        // asking the number formatter for an arbitrarily large digit buffer
        // when we already know that the atom cannot fit.
        let lower_digits = |bits: u64| u128::from(bits.saturating_sub(1) / 4 + 1);
        let required = match wide {
            Wide::Exact { ratio, .. } => {
                let mut digits =
                    lower_digits(ratio.numer().bits()) + u128::from(ratio.numer().is_negative());
                if !ratio.denom().is_one() {
                    digits += 1 + lower_digits(ratio.denom().bits());
                }
                digits
            }
            Wide::Decimal(d) if d.scale() != 0 => {
                (lower_digits(d.storage_bits()) + 1).max(u128::from(d.scale()) + 2)
            }
            Wide::Decimal(d) => lower_digits(d.storage_bits()),
        };
        if required > self.maximum.saturating_sub(self.bytes.len()) as u128 {
            return Err(error(self.span, OUTPUT_LIMIT));
        }
        Ok(())
    }
}

impl fmt::Write for Printer {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.limited_append(text).map_err(|why| {
            self.fault = Some(why);
            fmt::Error
        })
    }
}

enum Child {
    Value(V),
    Row(Rc<Table>, usize),
}

enum Open {
    Leaf,
    Descend(V),
    Follow(Cursor),
}

struct Follow {
    cursor: Cursor,
    index: usize,
    depth: u16,
}

enum Cursor {
    Values(SharedValues<V>, &'static str, &'static str),
    Dense(Rc<array::Dense>),
    Record(Fields),
    Dict(SharedValues<(V, V)>),
    Table(Rc<Table>),
    Columns(Rc<Table>, usize),
    Ordered(Fields, Rc<TableSchema>),
}

impl Cursor {
    fn close(&self) -> &'static str {
        match self {
            Self::Values(_, _, close) => close,
            Self::Record(_) | Self::Dict(_) | Self::Ordered(..) => "}",
            Self::Dense(_) | Self::Table(_) => "]",
            Self::Columns(table, _) => match table.schema().as_ref() {
                TableSchema::Named(_) => "}",
                TableSchema::Positional(_) => ")",
            },
        }
    }

    fn next(&self, i: usize, out: &mut Printer) -> R<Option<Child>> {
        let missing = || invariant(out.span, "missing script table field");
        let (value, separator, label) = match self {
            Self::Values(values, separator, _) => (values.get(i).cloned(), *separator, None),
            Self::Dense(values) => (values.get(i), " ", None),
            Self::Record(fields) => {
                let Some((label, value)) = fields.get(i) else {
                    return Ok(None);
                };
                (Some(value.clone()), "; ", Some(label))
            }
            Self::Dict(entries) => {
                let Some((key, value)) = entries.get(i / 2) else {
                    return Ok(None);
                };
                if i % 2 == 0 {
                    (Some(key.clone()), "; ", None)
                } else {
                    (Some(value.clone()), " : ", None)
                }
            }
            Self::Table(table) => {
                if i == table.len() {
                    return Ok(None);
                }
                if i != 0 {
                    out.text(" ")?;
                }
                return Ok(Some(Child::Row(table.clone(), i)));
            }
            Self::Columns(table, row) => match table.schema().as_ref() {
                TableSchema::Named(fields) => {
                    let Some((label, _)) = fields.get(i) else {
                        return Ok(None);
                    };
                    (
                        Some(table.cell(*row, i).ok_or_else(missing)?),
                        "; ",
                        Some(label.as_str()),
                    )
                }
                TableSchema::Positional(fields) => {
                    if i == fields.len() {
                        return Ok(None);
                    }
                    (Some(table.cell(*row, i).ok_or_else(missing)?), ", ", None)
                }
            },
            Self::Ordered(fields, schema) => {
                let TableSchema::Named(names) = schema.as_ref() else {
                    return Err(missing());
                };
                let Some((label, _)) = names.get(i) else {
                    return Ok(None);
                };
                (
                    Some(out.field(fields, label)?.ok_or_else(missing)?.clone()),
                    "; ",
                    Some(label.as_str()),
                )
            }
        };
        if let Some(value) = value {
            if i != 0 {
                out.text(separator)?;
            }
            if let Some(label) = label {
                out.text(label)?;
                out.text(" := ")?;
            }
            Ok(Some(Child::Value(value)))
        } else {
            Ok(None)
        }
    }
}

fn render(value: &V, style: Style) -> String {
    let inspect = matches!(style, Style::Inspect);
    let show = |v: &V| render(v, style);
    let join = |xs: &[V], sep: &str| xs.iter().map(show).collect::<Vec<_>>().join(sep);
    match value {
        V::Exact(n) if n.denominator() == 1 => n.numerator().to_string(),
        V::Exact(n) => format!("{}/{}", n.numerator(), n.denominator()),
        V::Wide(n) => format!("{n}"),
        V::Real(n) => n.to_string(),
        V::Complex([re, im]) => format!("cx({re}, {im})"),
        V::Bool(b) => if *b { "1b" } else { "0b" }.into(),
        V::String(s) if inspect => format!("{s:?}"),
        V::Char(c) if inspect => format!("{c:?}"),
        V::String(s) => s.to_string(),
        V::Char(c) => c.to_string(),
        V::Unit => "()".into(),
        V::Tuple(xs) => format!("({})", join(xs, ", ")),
        V::Dense(value) => value.render(show),
        V::Sequence(xs) => format!("[{}]", join(xs, " ")),
        V::Record(fs) => {
            let fields = fs
                .iter()
                .map(|(k, v)| format!("{k} := {}", show(v)))
                .collect::<Vec<_>>()
                .join("; ");
            if inspect {
                format!(".{{ {fields} }}")
            } else {
                format!("{{{fields}}}")
            }
        }
        V::Table(table) if inspect => table_view(table),
        V::Table(table) => format!(
            "#[{}]",
            table
                .iter()
                .map(|row| repr_table_row(&row, table.schema()))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        V::Dict(entries) => {
            let fields = entries
                .iter()
                .map(|(k, v)| format!("{} : {}", show(k), show(v)))
                .collect::<Vec<_>>()
                .join("; ");
            if inspect {
                format!("#{{ {fields} }}")
            } else {
                format!("#{{{fields}}}")
            }
        }
        V::Optional(None) => "?0".into(),
        V::Optional(Some(x)) => format!("?1 {}", show(x)),
        V::Variant(variant) if variant.fields.is_empty() => variant.name.to_string(),
        V::Variant(variant) => format!("{} {}", variant.name, join(&variant.fields, " ")),
        V::Outcome(Ok(v)) => format!("ok {}", show(v)),
        V::Outcome(Err(f)) => format!("err {}", show(&f.payload)),
        V::Fun(_) => "<function>".into(),
        V::Action(_) => "<action>".into(),
        V::ComposedAction(flavor, _) => flavor.display().into(),
        V::Lens(_) => "<lens>".into(),
        V::Query(_) => "<query>".into(),
        V::Stream(_) => "<stream>".into(),
    }
}

fn repr_table_row(row: &V, schema: &TableSchema) -> String {
    if let (V::Record(fields), TableSchema::Named(columns)) = (row, schema) {
        if fields
            .iter()
            .map(|(n, _)| n)
            .ne(columns.iter().map(|(n, _)| n.as_str()))
        {
            let ordered = columns
                .iter()
                .map(|(name, _)| {
                    fields
                        .iter()
                        .find(|(key, _)| *key == name)
                        .map(|(_, value)| format!("{name} := {}", repr(value)))
                })
                .collect::<Option<Vec<_>>>();
            if let Some(values) = ordered.filter(|_| fields.len() == columns.len()) {
                return format!("{{{}}}", values.join("; "));
            }
        }
    }
    repr(row)
}

fn table_view(table: &Table) -> String {
    let headers = match table.schema().as_ref() {
        TableSchema::Named(fields) => fields.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
        TableSchema::Positional(fields) => (1..=fields.len()).map(|i| format!(".{i}")).collect(),
    };
    if headers.is_empty() {
        return format!("#[ ]  ({} rows)", table.len());
    }
    let safe = |text: String| {
        let snippet = text.chars().take(32).collect::<String>();
        let mut escaped = String::new();
        for c in snippet.chars() {
            if c.is_control() {
                escaped.extend(c.escape_default())
            } else {
                escaped.push(c)
            }
        }
        if snippet.len() < text.len() {
            escaped.push_str("...")
        }
        escaped
    };
    let mut display = vec![headers.iter().map(|h| safe(h.clone())).collect::<Vec<_>>()];
    for row in table.iter().take(12) {
        let cells = match &row {
            V::Record(fs) => headers
                .iter()
                .map(|key| {
                    fs.iter()
                        .find(|(k, _)| *k == key)
                        .map(|(_, v)| safe(repr(v)))
                        .unwrap_or_else(|| "-".into())
                })
                .collect(),
            V::Tuple(xs) => xs.iter().map(|x| safe(repr(x))).collect(),
            _ => vec![safe(repr(&row))],
        };
        display.push(cells);
    }
    let width = (0..headers.len())
        .map(|i| {
            display
                .iter()
                .filter_map(|r| r.get(i))
                .map(|x| x.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect::<Vec<_>>();
    let mut out = Vec::new();
    for (i, row) in display.into_iter().enumerate() {
        out.push(
            row.into_iter()
                .zip(&width)
                .map(|(s, w)| format!("{s:<width$}", width = *w))
                .collect::<Vec<_>>()
                .join(" | "),
        );
        if i == 0 {
            out.push(
                width
                    .iter()
                    .map(|w| "-".repeat(*w))
                    .collect::<Vec<_>>()
                    .join("-+-"),
            )
        }
    }
    if table.len() > 12 {
        out.push(format!("... ({} rows total)", table.len()))
    }
    out.join("\n")
}

#[cfg(test)]
mod script_output_tests {
    use super::*;
    use crate::{
        hir_eval::{
            value::{Text, VariantValue},
            Control, Domain, ResourcePolicy, RuntimeOptions,
        },
        resolve::SymbolId,
        types::{Prim, Type},
    };

    fn sample(value: &V) {
        let expected = repr(value);
        let got = script_line(value, expected.len(), Span::default())
            .map_err(Control::into_error)
            .unwrap();
        assert_eq!(got.as_bytes(), expected.as_bytes());
        if !expected.is_empty() {
            let fault = script_line(value, expected.len() - 1, Span::default())
                .err()
                .map(Control::into_error)
                .expect("short output budget must fail");
            assert!(fault.message.contains(OUTPUT_LIMIT), "{fault:?}");
        }
    }

    #[test]
    fn scalar_text_preserves_output_spelling_but_never_renders_a_collection() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let wide = crate::hir_eval::parse_exact_value(
            "2400000000000000000000000000000000000000000",
            Domain::Integer,
        )
        .unwrap();
        for value in [
            wide,
            V::String(Text::copy("é😀").unwrap()),
            V::Char('猫'),
            V::Bool(false),
            V::Complex([2.0, -1.5]),
            V::Unit,
        ] {
            let expected = repr(&value);
            let V::String(actual) = render_text(value, Span::default())
                .map_err(Control::into_error)
                .unwrap()
            else {
                panic!("expected tracked text");
            };
            assert_eq!(actual.as_ref(), expected);
        }
        assert!(render_text(V::Optional(None), Span::default()).is_err());
    }

    #[test]
    fn scalar_width_centering_and_precision_are_deterministic() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let string = |s: &str| V::String(Text::copy(s).unwrap());
        for (value, options, expected) in [
            (string("é猫X"), "^6.2", "  é猫  "),
            (string("é猫X"), "^5.2", " é猫  "),
            (string("é猫X"), "<4", "é猫X "),
            (string("é猫X"), ">1", "é猫X"),
            (string("é猫X"), ".0", ""),
            (string("e\u{0301}"), ".1", "e"),
            (V::Real(0.125), "7.2", "   0.12"),
            (V::Real(0.375), ".2", "0.38"),
        ] {
            let V::String(actual) = format_text(value, options, Span::default())
                .map_err(Control::into_error)
                .unwrap()
            else {
                panic!("expected tracked text");
            };
            assert_eq!(actual.as_ref(), expected);
        }
        assert!(format_text(V::Bool(true), ".1", Span::default()).is_err());
    }

    #[test]
    fn bounded_print_retains_scalar_nested_and_table_spelling() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let text = V::String(Text::copy("é😀").unwrap());
        let integer = crate::hir_eval::exact_i128(6, Domain::Integer);
        let wide = crate::hir_eval::parse_exact_value(
            "2400000000000000000000000000000000000000000",
            Domain::Integer,
        )
        .unwrap();
        sample(&text);
        sample(&wide);
        sample(&V::Tuple(
            [
                V::Sequence([integer.clone(), V::Bool(false), V::Optional(None)].into()),
                V::Dict([(text.clone(), V::Char('猫')), (V::Unit, V::Real(-0.0))].into()),
                V::Optional(Some(Rc::new(V::Variant(Rc::new(VariantValue {
                    constructor: SymbolId(0),
                    name: Rc::from("tag"),
                    fields: [wide, V::Complex([0.125, -5.0])].into(),
                    depth: 1,
                }))))),
            ]
            .into(),
        ));
        let schema = Rc::new(TableSchema::Named(vec![
            ("a".into(), Type::Prim(Prim::S)),
            ("b".into(), Type::Prim(Prim::Z)),
        ]));
        let reordered =
            V::Record([("b".into(), integer.clone()), ("a".into(), text.clone())].into());
        sample(&Table::from_rows([reordered].into(), schema.clone()));
        let ordered = V::Record([("a".into(), text), ("b".into(), integer)].into());
        let packed = Table::from_checked_rows([ordered].into(), schema);
        assert!(matches!(&packed, V::Table(t) if t.columnar()));
        sample(&packed);
    }

    #[test]
    fn expanding_a_shared_dag_stops_without_retaining_the_staging_buffer() {
        let mut value = V::Unit;
        for _ in 0..60 {
            value = V::Tuple([value.clone(), value].into());
        }
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let before = resources::available_memory();
        let result = script_line(&value, 1024, Span::default());
        let fault = result
            .err()
            .map(Control::into_error)
            .expect("shared DAG exceeds its cap");
        assert!(fault.message.contains(OUTPUT_LIMIT), "{fault:?}");
        assert_eq!(resources::available_memory(), before);
    }

    #[test]
    fn output_work_failure_and_cancel_are_fatal_before_publication() {
        let _scope = resources::enter(RuntimeOptions {
            resources: ResourcePolicy {
                max_work: 30,
                ..ResourcePolicy::default()
            },
            ..RuntimeOptions::default()
        })
        .unwrap();
        let value = V::Sequence(vec![V::Unit; 500].into());
        let fault = script_line(&value, 4096, Span::default())
            .err()
            .map(Control::into_error)
            .expect("too many expanded values");
        assert!(fault.message.contains(resources::WORK_LIMIT), "{fault:?}");

        let token = crate::hir_eval::CancellationToken::new();
        token.cancel();
        let _cancel = cancellation::Scope::enter(Some(&token));
        let fault = script_line(&V::Unit, 4096, Span::default())
            .err()
            .map(Control::into_error)
            .expect("cancelled renderer must stop");
        assert!(fault.message.contains(cancellation::CANCELLED), "{fault:?}");
    }
}
