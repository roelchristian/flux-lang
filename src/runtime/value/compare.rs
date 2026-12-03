//! Equality, ordering and hash-compatible structural keys.
use super::{
    super::{cancellation::Periodic, resources},
    Text, V,
};
use crate::hir_eval::{wide, NumericResult};
use crate::{hir::TableSchema, types::Type};
use num_rational::BigRational;
use num_traits::ToPrimitive;
use std::cmp::Ordering;
#[cfg(test)]
use std::rc::Rc;

// A schema's stored order controls presentation, not structural equality.
// Preserve order for tuple slots and retain lexical identity for nominal types.
fn same_field_types(a: &[(String, Type)], b: &[(String, Type)]) -> bool {
    a.len() == b.len()
        && a.iter().all(|(name, ty)| {
            b.iter()
                .find(|(other, _)| name == other)
                .is_some_and(|(_, rhs)| same_type_layout(ty, rhs))
        })
}
fn same_tuple_types(a: &[Type], b: &[Type]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_type_layout(a, b))
}
fn same_type_layout(a: &Type, b: &Type) -> bool {
    use Type::*;
    match (a, b) {
        (Record(a), Record(b)) => a.tail == b.tail && same_field_types(&a.fields, &b.fields),
        (Tuple(a), Tuple(b)) => same_tuple_types(a, b),
        (Applied(a, args), Applied(b, other)) => a == b && same_tuple_types(args, other),
        (Seq(a), Seq(b))
        | (Table(a), Table(b))
        | (Optional(a), Optional(b))
        | (Action(a), Action(b)) => same_type_layout(a, b),
        (Dict(a, b), Dict(c, d)) | (Result(a, b), Result(c, d)) | (Fun(a, b), Fun(c, d)) => {
            same_type_layout(a, c) && same_type_layout(b, d)
        }
        _ => a == b,
    }
}
fn same_table_layout(a: &TableSchema, b: &TableSchema) -> bool {
    a == b
        || match (a, b) {
            (TableSchema::Named(a), TableSchema::Named(b)) => same_field_types(a, b),
            (TableSchema::Positional(a), TableSchema::Positional(b)) => same_tuple_types(a, b),
            _ => false,
        }
}
/// A budget handle belongs to this evaluation and is shared by the
/// optimized and generic representation walkers. The unmetered observer
/// path has no budget or cancellation polling.
struct CompareMeter {
    work: Option<resources::WorkBudget>,
    cancellation: Periodic,
}

impl CompareMeter {
    fn new() -> Self {
        Self {
            work: resources::active_work_budget(),
            cancellation: Periodic::new(),
        }
    }

    fn charge(&self, units: usize) -> NumericResult<()> {
        self.cancellation.step()?;
        match (&self.work, units) {
            (Some(work), 1..) => work.charge(units),
            _ => Ok(()),
        }
    }
}

fn debit(meter: Option<&CompareMeter>, units: usize) -> NumericResult<()> {
    meter.map_or(Ok(()), |meter| meter.charge(units))
}

fn equality_bytes(left: &str, right: &str) -> usize {
    if left.len() == right.len() {
        resources::byte_work(left.len())
    } else {
        0
    }
}

/// Use the stored coefficient and magnitude widths without materializing
/// a ratio. A decimal denominator of 10^scale needs at most four bits per
/// position. Short scalar comparisons retain their existing dispatch cost.
fn wide_comparison_work(value: &V) -> usize {
    use wide::Wide;
    let V::Wide(value) = value else {
        return 0;
    };
    let bits = match value.repr() {
        Wide::Exact { ratio, .. } => ratio.numer().bits().saturating_add(ratio.denom().bits()),
        Wide::Decimal(value) => value
            .storage_bits()
            .saturating_add(u64::from(value.scale()).saturating_mul(4)),
    };
    usize::try_from(bits.div_ceil(512)).unwrap_or(usize::MAX)
}

fn debit_pair(meter: Option<&CompareMeter>, left: &V, right: &V, base: usize) -> NumericResult<()> {
    if meter.is_none() {
        return Ok(());
    }
    let bytes = match (left, right) {
        (V::String(left), V::String(right)) => equality_bytes(left, right),
        (V::Exact(_) | V::Wide(_), V::Exact(_) | V::Wide(_)) => {
            wide_comparison_work(left).saturating_add(wide_comparison_work(right))
        }
        _ => 0,
    };
    debit(meter, base.saturating_add(bytes))
}

/// Structural comparison without charging an evaluator (e.g. a trusted
/// observer or specialized fixed-size scalar path).
pub(in crate::hir_eval) fn equal(a: &V, b: &V) -> bool {
    equal_with(a, b, None, 0).unwrap_or(false)
}

/// The operation's dispatch already pays for a fixed-size scalar. Charge
/// each subsequent structural visit, label probe, or variable-width text
/// payload in the same order for both ordinary and packed values.
pub(in crate::hir_eval) fn equal_metered(a: &V, b: &V) -> NumericResult<bool> {
    equal_with(a, b, Some(&CompareMeter::new()), 0)
}

/// A stack-safe structural comparison. Siblings are visited one at a time,
/// so flat arrays use constant auxiliary space and only handles are copied.
fn equal_with(a: &V, b: &V, meter: Option<&CompareMeter>, base: usize) -> NumericResult<bool> {
    debit_pair(meter, a, b, base)?;
    if let Some(answer) = atomic_equal(a, b) {
        return Ok(answer);
    }
    let mut parents = Vec::<Cursor>::new();
    let mut current = None;
    let (mut a, mut b) = (a.clone(), b.clone());
    loop {
        match atomic_equal(&a, &b) {
            Some(false) => return Ok(false),
            Some(true) => (),
            None => {
                let n = match (&a, &b) {
                    (V::Dense(x), V::Dense(y)) if x.shape() == y.shape() => x.len(),
                    (V::Tuple(x), V::Tuple(y)) | (V::Sequence(x), V::Sequence(y))
                        if x.len() == y.len() =>
                    {
                        x.len()
                    }
                    (V::Record(x), V::Record(y)) if x.len() == y.len() => x.len(),
                    (V::Dict(x), V::Dict(y)) if x.len() == y.len() => x.len(),
                    (V::Table(x), V::Table(y))
                        if x.len() == y.len() && same_table_layout(x.schema(), y.schema()) =>
                    {
                        x.len()
                    }
                    (V::Variant(x), V::Variant(y))
                        if x.constructor == y.constructor && x.fields.len() == y.fields.len() =>
                    {
                        x.fields.len()
                    }
                    (V::Optional(Some(x)), V::Optional(Some(y)))
                    | (V::Outcome(Ok(x)), V::Outcome(Ok(y))) => {
                        debit_pair(meter, x, y, 1)?;
                        (a, b) = ((**x).clone(), (**y).clone());
                        continue;
                    }
                    (V::Outcome(Err(x)), V::Outcome(Err(y))) => {
                        debit_pair(meter, &x.payload, &y.payload, 1)?;
                        (a, b) = ((*x.payload).clone(), (*y.payload).clone());
                        continue;
                    }
                    _ => return Ok(false),
                };
                if n != 0 {
                    if let Some(parent) = current.replace(Cursor {
                        left: a,
                        right: b,
                        index: 0,
                        len: n,
                    }) {
                        parents.push(parent);
                    }
                }
            }
        }
        let Some(c) = current.as_mut() else {
            return Ok(true);
        };
        let Some(children) = c.pair(meter)? else {
            return Ok(false);
        };
        (a, b) = children;
        debit_pair(meter, &a, &b, 1)?;
        c.index += 1;
        if c.index == c.len {
            current = parents.pop();
        }
    }
}
struct Cursor {
    left: V,
    right: V,
    index: usize,
    len: usize,
}

impl Cursor {
    fn pair(&self, meter: Option<&CompareMeter>) -> NumericResult<Option<(V, V)>> {
        let i = self.index;
        Ok(Some(match (&self.left, &self.right) {
            (V::Tuple(x), V::Tuple(y)) | (V::Sequence(x), V::Sequence(y)) => {
                (x[i].clone(), y[i].clone())
            }
            (V::Variant(x), V::Variant(y)) => (x.fields[i].clone(), y.fields[i].clone()),
            (V::Dense(x), V::Dense(y)) => (x.value(i), y.value(i)),
            (V::Table(x), V::Table(y)) => match (x.get(i), y.get(i)) {
                (Some(left), Some(right)) => (left, right),
                _ => return Ok(None),
            },
            (V::Record(x), V::Record(y)) => {
                let (name, v) = x.get(i).expect("checked record index");
                let Some(w) = record_field(y, i, name, meter)? else {
                    return Ok(None);
                };
                (v.clone(), w.clone())
            }
            (V::Dict(x), V::Dict(y)) => {
                let (key, v) = &x[i];
                let Some(w) = find_key_with(y, key, meter)? else {
                    return Ok(None);
                };
                (v.clone(), w.clone())
            }
            _ => return Ok(None),
        }))
    }
}

pub(in crate::hir_eval) fn find_key<'a>(
    entries: &'a [(V, V)],
    key: &V,
) -> NumericResult<Option<&'a V>> {
    let meter = CompareMeter::new();
    for (candidate, value) in entries {
        if equal_with(candidate, key, Some(&meter), 1)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn find_key_with<'a>(
    entries: &'a [(V, V)],
    key: &V,
    meter: Option<&CompareMeter>,
) -> NumericResult<Option<&'a V>> {
    // Hash disallows nested dictionaries as keys. Each candidate probe is
    // logical work and must visit the same fields in the two paths.
    let borrowed = resources::optimized() && matches!(key, V::Record(_));
    for (candidate, value) in entries {
        let same = if borrowed {
            borrowed_record_key_equal(key, candidate, meter)?
        } else {
            equal_with(key, candidate, meter, 1)?
        };
        if same {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn record_field<'a>(
    fields: &'a super::Record,
    index: usize,
    name: &str,
    meter: Option<&CompareMeter>,
) -> NumericResult<Option<&'a V>> {
    let same = |label: &str| -> NumericResult<bool> {
        debit(meter, 1 + equality_bytes(label, name))?;
        Ok(label == name)
    };
    let (field, value) = fields.get(index).expect("checked record index");
    if same(field)? {
        return Ok(Some(value));
    }
    for (field, value) in fields.iter() {
        if same(field)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn borrowed_record_key_equal(
    left: &V,
    right: &V,
    meter: Option<&CompareMeter>,
) -> NumericResult<bool> {
    let (V::Record(x), V::Record(y)) = (left, right) else {
        return equal_with(left, right, meter, 1);
    };
    debit(meter, 1)?;
    if x.len() != y.len() {
        return Ok(false);
    }
    for (index, (name, value)) in x.iter().enumerate() {
        let Some(other) = record_field(y, index, name, meter)? else {
            return Ok(false);
        };
        if !equal_with(value, other, meter, 1)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn atomic_equal(a: &V, b: &V) -> Option<bool> {
    Some(match (a, b) {
        (V::Exact(a), V::Exact(b)) => {
            a.numerator() == b.numerator() && a.denominator() == b.denominator()
        }
        (V::Exact(_) | V::Wide(_), V::Exact(_) | V::Wide(_)) => {
            order(a, b).is_ok_and(|v| v.is_eq())
        }
        (V::Real(a), V::Real(b)) => a == b,
        (V::Complex(a), V::Complex(b)) => a == b,
        (V::Bool(a), V::Bool(b)) => a == b,
        (V::String(a), V::String(b)) => a == b,
        (V::Char(a), V::Char(b)) => a == b,
        (V::Unit, V::Unit) | (V::Optional(None), V::Optional(None)) => true,
        _ => return None,
    })
}

pub(in crate::hir_eval) const KEY_WORK_LIMIT: usize = 64 * 1024 * 1024;

#[derive(PartialEq, Eq, Hash)]
pub(in crate::hir_eval) enum Key {
    Num(i128, i128),
    WideNum(Box<BigRational>),
    Real(u64),
    Bool(bool),
    Str(Text),
    Char(char),
    Unit,
    None,
    Some(Box<Key>),
    Tuple(Box<[Key]>),
    Record(Box<[(Box<str>, Key)]>),
    Variant(crate::resolve::SymbolId, Box<[Key]>),
}

pub(in crate::hir_eval) fn key_metered(v: &V) -> NumericResult<Option<Key>> {
    let mut budget = KEY_WORK_LIMIT;
    let key = key_with_budget(v, &mut budget, 0);
    resources::charge_native_work(canonical_key_work(KEY_WORK_LIMIT - budget))?;
    Ok(key)
}

/// Deterministic key cost: the canonical traversal once, independent of a
/// randomized host index's actual hash probes and collisions.
pub(in crate::hir_eval) fn canonical_key_work(variable_bytes: usize) -> usize {
    1 + variable_bytes / std::mem::size_of::<Key>()
}
pub(in crate::hir_eval) fn key_with_budget(v: &V, budget: &mut usize, depth: usize) -> Option<Key> {
    if depth >= 128 {
        return None;
    }
    *budget = budget.checked_sub(std::mem::size_of::<Key>())?;
    Some(match v {
        V::Exact(x) => Key::Num(x.numerator(), x.denominator()),
        V::Wide(_) => {
            let q = wide::ratio(v).ok()?;
            let bytes = (q.numer().bits() + q.denom().bits()).div_ceil(8);
            *budget = budget.checked_sub(usize::try_from(bytes).ok()?)?;
            if let (Some(n), Some(d)) = (q.numer().to_i128(), q.denom().to_i128()) {
                Key::Num(n, d)
            } else {
                Key::WideNum(Box::new(q))
            }
        }
        V::Real(r) => Key::Real(if *r == 0.0 { 0 } else { r.to_bits() }),
        V::Bool(b) => Key::Bool(*b),
        V::String(s) => {
            *budget = budget.checked_sub(s.len())?;
            Key::Str(s.clone())
        }
        V::Char(c) => Key::Char(*c),
        V::Unit => Key::Unit,
        V::Optional(None) => Key::None,
        V::Optional(Some(x)) => Key::Some(Box::new(key_with_budget(x, budget, depth + 1)?)),
        V::Tuple(xs) => Key::Tuple(key_parts(xs, budget, depth + 1)?),
        V::Variant(v) => Key::Variant(v.constructor, key_parts(&v.fields, budget, depth + 1)?),
        V::Record(fields) => {
            // Labels are significant, declaration and storage order are not.
            // Preflight the fixed slot overhead before reserving or cloning.
            let slot = std::mem::size_of::<(Box<str>, Key)>() - std::mem::size_of::<Key>();
            *budget = budget.checked_sub(fields.len().checked_mul(slot)?)?;
            preflight_keys(fields.len(), *budget)?;
            let mut entries = Vec::new();
            entries.try_reserve_exact(fields.len()).ok()?;
            for (name, value) in fields.iter() {
                *budget = budget.checked_sub(name.len())?;
                entries.push((
                    Box::<str>::from(name),
                    key_with_budget(value, budget, depth + 1)?,
                ));
            }
            entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            Key::Record(entries.into_boxed_slice())
        }
        _ => return None,
    })
}
fn preflight_keys(n: usize, budget: usize) -> Option<()> {
    (n.checked_mul(std::mem::size_of::<Key>())? <= budget).then_some(())
}

fn key_parts(parts: &[V], budget: &mut usize, depth: usize) -> Option<Box<[Key]>> {
    preflight_keys(parts.len(), *budget)?;
    let mut out = Vec::new();
    out.try_reserve_exact(parts.len()).ok()?;
    for part in parts {
        out.push(key_with_budget(part, budget, depth)?);
    }
    Some(out.into_boxed_slice())
}

pub(in crate::hir_eval) fn order(a: &V, b: &V) -> NumericResult<Ordering> {
    match (a, b) {
        (V::Exact(a), V::Exact(b)) => Ok(a.order(*b)),
        (V::Wide(a), V::Wide(b)) => match (a.repr(), b.repr()) {
            (wide::Wide::Exact { ratio: a, .. }, wide::Wide::Exact { ratio: b, .. }) => {
                Ok(a.cmp(b))
            }
            (wide::Wide::Decimal(a), wide::Wide::Decimal(b)) => Ok(a.numeric_order(b)),
            (wide::Wide::Exact { ratio: a, .. }, wide::Wide::Decimal(b)) => Ok(a.cmp(&b.exact()?)),
            (wide::Wide::Decimal(a), wide::Wide::Exact { ratio: b, .. }) => Ok(a.exact()?.cmp(b)),
        },
        (V::Exact(_) | V::Wide(_), V::Exact(_) | V::Wide(_)) => {
            Ok(wide::ratio(a)?.cmp(&wide::ratio(b)?))
        }
        (V::Real(a), V::Real(b)) => a.partial_cmp(b).ok_or("nonfinite real result"),
        (V::String(a), V::String(b)) => Ok(a.cmp(b)),
        (V::Char(a), V::Char(b)) => Ok(a.cmp(b)),
        _ => Err("values are not comparable in this backend"),
    }
}

/// Both callers are synchronous value-only kernels with the execution's
/// already-owned work account. Their existing polls surround this comparison;
/// taking another evaluator tick here would change cancellation precedence.
pub(in crate::hir_eval) fn order_metered(
    a: &V,
    b: &V,
    budget: &resources::WorkBudget,
) -> NumericResult<Ordering> {
    let work = match (a, b) {
        (V::String(a), V::String(b)) => resources::byte_work(a.len().min(b.len())),
        (V::Exact(_) | V::Wide(_), V::Exact(_) | V::Wide(_)) => {
            wide_comparison_work(a).saturating_add(wide_comparison_work(b))
        }
        _ => 0,
    };
    if work != 0 {
        budget.charge(work)?;
    }
    order(a, b)
}

/// Sorting charges a stable logical comparison allowance independent of the
/// host sorting algorithm's actual order. The widest key provides a
/// conservative byte weight for each comparison.
pub(in crate::hir_eval) fn sort_work<'a>(
    count: usize,
    keys: impl IntoIterator<Item = &'a V>,
) -> NumericResult<usize> {
    if count <= 1 {
        return Ok(0);
    }
    let levels = (usize::BITS - (count - 1).leading_zeros()) as usize;
    let longest = keys
        .into_iter()
        .map(|key| match key {
            V::String(text) => resources::byte_work(text.len()),
            other => wide_comparison_work(other).saturating_mul(2),
        })
        .max()
        .unwrap_or(0);
    count
        .checked_mul(levels)
        .and_then(|work| work.checked_mul(longest.checked_add(1)?))
        .ok_or(resources::WORK_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hir_eval::value::VariantValue, resolve::SymbolId};

    #[test]
    fn pondus_order_metered_charges_only_the_explicit_live_budget() {
        use crate::hir_eval::{Domain, RuntimeOptions};

        let policy = |fuel| {
            let mut options = RuntimeOptions::default();
            options.resources.max_work = fuel;
            options
        };
        let a = V::String(Text::adopt("a".repeat(129)).unwrap());
        let b = V::String(Text::adopt("b".repeat(130)).unwrap());
        let wide = |offset: u8| {
            let magnitude = (num_bigint::BigInt::from(1u8) << 600) + offset;
            wide::ratio_value(BigRational::from_integer(magnitude), Domain::Integer).unwrap()
        };
        let (low, high) = (wide(1), wide(2));
        let outer = resources::enter(policy(6)).unwrap();
        let old = outer.work();
        {
            let inner = resources::enter(policy(5)).unwrap();
            let current = inner.work();
            // Narrowest string operand: ceil(129 / 64) = 3.
            assert_eq!(order_metered(&a, &b, &old), Ok(Ordering::Less));
            assert_eq!(old.remaining(), 3);
            assert_eq!(current.remaining(), 5);
            resources::charge_native_work(1).unwrap();
            // Each wide operand has 601 numerator bits plus one denominator
            // bit, costing two 512-bit quanta per operand.
            assert_eq!(order_metered(&low, &high, &old), Err(resources::WORK_LIMIT));
            assert_eq!(old.remaining(), 3);
            assert_eq!(order_metered(&low, &high, &current), Ok(Ordering::Less));
            assert_eq!(current.remaining(), 0);
            assert_eq!(old.remaining(), 3);
        }
        resources::charge_native_work(3).unwrap();
        assert_eq!(old.remaining(), 0);
        assert_eq!(
            order_metered(&V::Char('a'), &V::Char('b'), &old),
            Ok(Ordering::Less),
        );
        assert_eq!(old.remaining(), 0);
    }

    #[test]
    fn wide_order_agrees_with_exact_rational_order() {
        use crate::hir_eval::{decimal, Domain};
        let leading = "0".repeat(4095);
        let values = [
            decimal::decimal_literal(&format!("-0.{leading}2")).unwrap(),
            decimal::decimal_literal(&format!("0.{leading}1")).unwrap(),
            decimal::decimal_literal(&format!("0.{leading}10")).unwrap(),
            decimal::decimal_literal(&format!("0.{leading}2")).unwrap(),
            wide::ratio_value(
                BigRational::from_integer((1_u128 << 127).into()),
                Domain::Integer,
            )
            .unwrap(),
        ];
        for a in &values {
            for b in &values {
                assert_eq!(
                    order(a, b).unwrap(),
                    wide::ratio(a).unwrap().cmp(&wide::ratio(b).unwrap()),
                );
            }
        }
    }

    #[test]
    fn deep_nominal_equality_needs_no_recursive_control_stack() {
        fn nest(depth: usize, leaf: bool) -> Vec<V> {
            let mut roots = vec![V::Bool(leaf)];
            for _ in 0..depth {
                roots.push(V::Variant(Rc::new(VariantValue {
                    constructor: SymbolId(3),
                    name: "node".into(),
                    fields: [roots.last().unwrap().clone()].into(),
                    depth: roots.len() as u16,
                })));
            }
            roots
        }
        let mut a = nest(4096, false);
        let mut b = nest(4096, false);
        let mut c = nest(4096, true);
        assert!(equal(a.last().unwrap(), b.last().unwrap()));
        assert!(!equal(a.last().unwrap(), c.last().unwrap()));
        let mut allowance = KEY_WORK_LIMIT;
        assert!(key_with_budget(a.last().unwrap(), &mut allowance, 0).is_none());
        // Keep destruction of the test's synthetic chain outside this test
        // of comparison traversal.
        while a.pop().is_some() {}
        while b.pop().is_some() {}
        while c.pop().is_some() {}
    }
}

#[cfg(test)]
#[path = "compare/pondus_tests.rs"]
mod pondus_tests;
