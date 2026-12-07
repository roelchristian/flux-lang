//! Immutable checked tables. The language schema is independent of layout.
use super::{as_seq, error, invariant, resources, Function, Rc, Span, TableSchema, R, V};
use crate::hir_eval::resources::SharedValues;
use crate::types::Type;

mod column;
use column::Column;

/// Resolve a checked table projection without materialising a row.
pub(super) fn field_slot<'a>(schema: &'a TableSchema, field: &str) -> Option<(usize, &'a Type)> {
    match schema {
        TableSchema::Named(fields) => fields
            .iter()
            .enumerate()
            .find_map(|(slot, (name, ty))| (name == field).then_some((slot, ty))),
        TableSchema::Positional(fields) => {
            let slot = field.parse::<usize>().ok()?.checked_sub(1)?;
            Some((slot, fields.get(slot)?))
        }
    }
}

pub(super) struct Table {
    schema: Rc<TableSchema>,
    storage: Storage,
    rows: Selection,
}

#[derive(Clone)]
enum Storage {
    Rows { values: SharedValues<V> },
    Columns(Rc<Columns>),
}

struct Columns {
    values: Vec<Rc<Column>>,
    height: usize,
    _memory: resources::MemoryReservation,
}

impl Columns {
    fn with_capacity(height: usize, width: usize) -> Option<Self> {
        let memory = resources::reserve_for::<Rc<Column>>(width).ok()?;
        let mut values = Vec::new();
        values.try_reserve_exact(width).ok()?;
        Some(Self {
            values,
            height,
            _memory: memory,
        })
    }
}

struct Indices {
    values: Vec<usize>,
    _memory: resources::MemoryReservation,
}

#[derive(Clone)]
struct Selection {
    offset: usize,
    len: usize,
    reverse: bool,
    indices: Option<Rc<Indices>>,
}

impl Selection {
    fn all(len: usize) -> Self {
        Self {
            offset: 0,
            len,
            reverse: false,
            indices: None,
        }
    }

    fn identity(&self, backing: usize) -> bool {
        self.indices.is_none() && self.offset == 0 && self.len == backing && !self.reverse
    }

    fn index(&self, row: usize) -> Option<usize> {
        if row >= self.len {
            return None;
        }
        let relative = if self.reverse {
            self.len - 1 - row
        } else {
            row
        };
        let absolute = self.offset + relative;
        match &self.indices {
            Some(indices) => indices.values.get(absolute).copied(),
            None => Some(absolute),
        }
    }

    fn slice(&self, start: usize, end: usize) -> Self {
        Self {
            offset: self.offset + if self.reverse { self.len - end } else { start },
            len: end - start,
            reverse: self.reverse,
            indices: self.indices.clone(),
        }
    }
}

fn width(schema: &TableSchema) -> usize {
    match schema {
        TableSchema::Named(fields) => fields.len(),
        TableSchema::Positional(fields) => fields.len(),
    }
}

fn slot_type(schema: &TableSchema, slot: usize) -> &Type {
    match schema {
        TableSchema::Named(fields) => &fields[slot].1,
        TableSchema::Positional(fields) => &fields[slot],
    }
}

// A structural record may have the same checked field names/types in a
// different order. That remains observable from :# and row callbacks.
fn fits_storage_order(row: &V, schema: &TableSchema) -> bool {
    match (row, schema) {
        (V::Tuple(row), TableSchema::Positional(slots)) => row.len() == slots.len(),
        (V::Record(row), TableSchema::Named(fields)) => row
            .iter()
            .map(|(name, _)| name)
            .eq(fields.iter().map(|(name, _)| name.as_str())),
        _ => false,
    }
}

fn matches_absent_payloads(ty: &Type, value: &V) -> bool {
    if ty.find_map(Type::variable_id).is_none() {
        return true;
    }
    match (ty, value) {
        (Type::Optional(_), V::Optional(None)) => true,
        (Type::Optional(item), V::Optional(Some(payload))) => {
            matches_absent_payloads(item, payload)
        }
        (Type::Tuple(types), V::Tuple(values)) => {
            types.len() == values.len()
                && types
                    .iter()
                    .zip(values.iter())
                    .all(|(ty, value)| matches_absent_payloads(ty, value))
        }
        (Type::Record(row), V::Record(fields)) if row.tail.is_none() => {
            row.fields.len() == fields.len()
                && row.fields.iter().all(|(label, ty)| {
                    fields
                        .iter()
                        .find(|(name, _)| *name == label)
                        .is_some_and(|(_, value)| matches_absent_payloads(ty, value))
                })
        }
        _ => false,
    }
}

impl Table {
    fn value(schema: Rc<TableSchema>, storage: Storage, height: usize) -> V {
        V::Table(Rc::new(Self {
            schema,
            rows: Selection::all(height),
            storage,
        }))
    }

    pub(super) fn from_rows(rows: SharedValues<V>, schema: Rc<TableSchema>) -> V {
        let height = rows.len();
        Self::value(schema, Storage::Rows { values: rows }, height)
    }

    /// Admit the row slots of a native/shared producer once, retaining the
    /// same backing if its source sequence was already admitted.
    pub(super) fn try_from_rows(
        rows: SharedValues<V>,
        schema: Rc<TableSchema>,
        span: Span,
    ) -> R<V> {
        rows.track().map_err(|why| error(span, why))?;
        Ok(Self::from_rows(rows, schema))
    }

    /// An owned materialization keeps its tracked row-slot reservations
    /// through views. Row payloads own their reservations independently.
    pub(super) fn from_rows_tracked(
        rows: Vec<V>,
        schema: Rc<TableSchema>,
        memory: Vec<resources::MemoryReservation>,
    ) -> V {
        let height = rows.len();
        Self::value(
            schema,
            Storage::Rows {
                values: SharedValues::adopt(rows, memory),
            },
            height,
        )
    }

    pub(super) fn from_checked_rows(rows: SharedValues<V>, schema: Rc<TableSchema>) -> V {
        if resources::optimized() && rows.iter().all(|row| fits_storage_order(row, &schema)) {
            let columns = Self::from_checked_cells(schema.clone(), rows.len(), |row, slot| {
                Ok::<_, std::convert::Infallible>(match &rows[row] {
                    V::Record(fields) => fields.get(slot).expect("checked record index").1.clone(),
                    V::Tuple(fields) => fields[slot].clone(),
                    _ => unreachable!("checked table storage order"),
                })
            });
            if let Some(Ok(columns)) = columns {
                return columns;
            }
        }
        Self::from_rows(rows, schema)
    }

    /// Build checked cells in logical row order and schema column order,
    /// without allocating typed records. Callers must own a pure decoder
    /// and retain the input for their ordinary path if storage is declined.
    pub(super) fn from_checked_cells<E>(
        schema: Rc<TableSchema>,
        height: usize,
        mut decode: impl FnMut(usize, usize) -> Result<V, E>,
    ) -> Option<Result<V, E>> {
        if !resources::optimized() || height > resources::limits().max_elements {
            return None;
        }
        let width = width(&schema);
        let mut columns = Columns::with_capacity(height, width)?;
        if width == 0 {
            return Some(Ok(Self::value(
                schema,
                Storage::Columns(Rc::new(columns)),
                height,
            )));
        }
        for slot in 0..width {
            columns
                .values
                .push(Rc::new(Column::new(slot_type(&schema, slot), height)?));
        }
        for row in 0..height {
            for (slot, column) in columns.values.iter_mut().enumerate() {
                match decode(row, slot) {
                    Ok(value) => Rc::get_mut(column)
                        .expect("column is exclusive during construction")
                        .push(row, value, height)?,
                    Err(error) => return Some(Err(error)),
                }
            }
        }
        Some(Ok(Self::value(
            schema,
            Storage::Columns(Rc::new(columns)),
            height,
        )))
    }

    /// Direct sharing for explicitly column-shaped named input. None means
    /// the caller must use its ordinary row path, not that a row was lost.
    pub(super) fn from_column_record(
        record: &V,
        schema: Rc<TableSchema>,
        span: Span,
    ) -> Option<R<V>> {
        if !resources::optimized() || !fits_storage_order(record, &schema) {
            return None;
        }
        let V::Record(fields) = record else {
            return None;
        };
        let mut height = None;
        for (_, column) in fields.iter() {
            let xs = match as_seq(column) {
                Ok(xs) => xs,
                Err(why) => return Some(Err(error(span, why))),
            };
            if height.is_some_and(|height| height != xs.len()) {
                return Some(Err(error(span, "record columns have unequal lengths")));
            }
            height = Some(xs.len());
        }
        let height = height.unwrap_or(0);
        if height > resources::limits().max_elements {
            return None;
        }
        let mut columns = Columns::with_capacity(height, fields.len())?;
        for (_, value) in fields.iter() {
            let V::Sequence(xs) = value else {
                unreachable!("validated source columns");
            };
            columns
                .values
                .push(Rc::new(Column::from_shared(xs.clone())?));
        }
        Some(Ok(Self::value(
            schema,
            Storage::Columns(Rc::new(columns)),
            height,
        )))
    }

    /// Reorder, rename, or repeat checked columns without copying their
    /// payloads. Selection and zero-field table height travel with the view.
    pub(super) fn try_project_columns(
        &self,
        target: Rc<TableSchema>,
        fields: &[&str],
    ) -> Option<V> {
        let (Storage::Columns(source), TableSchema::Named(target_fields)) =
            (&self.storage, target.as_ref())
        else {
            return None;
        };
        if target_fields.len() != fields.len() {
            return None;
        }
        let mut columns = Columns::with_capacity(source.height, fields.len())?;
        for ((_, ty), field) in target_fields.iter().zip(fields) {
            let slot = self.slot(field)?;
            let column = source.values.get(slot)?;
            if slot_type(&self.schema, slot) != ty {
                return None;
            }
            columns.values.push(column.clone());
        }
        Some(V::Table(Rc::new(Self {
            schema: target,
            storage: Storage::Columns(Rc::new(columns)),
            rows: self.rows.clone(),
        })))
    }

    pub(super) fn schema(&self) -> &Rc<TableSchema> {
        &self.schema
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len
    }

    pub(super) fn matches_empty_schema(
        &self,
        program: &crate::hir::HirProgram,
        row: &Type,
    ) -> bool {
        self.len() == 0 && self.matches_schema_instance(program, row)
    }

    pub(super) fn matches_absent_optionals(&self, authored_row: &Type) -> bool {
        if self.len() == 0 || authored_row.find_map(Type::variable_id).is_none() {
            return false;
        }
        let checked_column = |slot, ty: &Type| {
            ty.find_map(Type::variable_id).is_none()
                || (0..self.len()).all(|index| {
                    self.cell(index, slot)
                        .is_some_and(|value| matches_absent_payloads(ty, &value))
                })
        };
        match (authored_row, self.schema().as_ref()) {
            (Type::Record(row), TableSchema::Named(_)) if row.tail.is_none() => row
                .fields
                .iter()
                .all(|(name, ty)| self.slot(name).is_some_and(|slot| checked_column(slot, ty))),
            (Type::Tuple(fields), TableSchema::Positional(_)) => fields
                .iter()
                .enumerate()
                .all(|(slot, ty)| checked_column(slot, ty)),
            _ => false,
        }
    }

    pub(super) fn matches_schema_instance(
        &self,
        program: &crate::hir::HirProgram,
        row: &Type,
    ) -> bool {
        use crate::{
            hir::executable::{equivalent_type, signature_instance_in},
            types::Row,
        };

        if let Some(declared) = program.nominal_row(row) {
            let TableSchema::Named(actual) = self.schema.as_ref() else {
                return false;
            };
            let is_concrete = |ty: &Type| {
                ty.find_map(|part| {
                    (part.variable_id().is_some()
                        || part.constructor_variable_id().is_some()
                        || matches!(part, Type::Record(fields) if fields.tail.is_some()))
                    .then_some(())
                })
                .is_none()
            };
            // The caller supplies the checked nominal instance. Here we only
            // compare its declared fields to the live table by label.
            return is_concrete(row)
                && declared.tail.is_none()
                && declared.fields.len() == actual.len()
                && declared.fields.iter().all(|(name, ty)| {
                    is_concrete(ty)
                        && field_slot(&self.schema, name)
                            .is_some_and(|(_, actual)| equivalent_type(ty, actual))
                });
        }

        let actual = match (row, self.schema.as_ref()) {
            (Type::Record(row), TableSchema::Named(fields)) if row.tail.is_none() => {
                Type::Record(Row {
                    fields: fields.clone(),
                    tail: None,
                })
            }
            (Type::Tuple(_), TableSchema::Positional(fields)) => Type::Tuple(fields.clone()),
            _ => return false,
        };
        // A checked use can rename an ordinary variable. The producer's
        // name remains observable in the existing table schema.
        signature_instance_in(Some(program), row, &actual)
            && signature_instance_in(Some(program), &actual, row)
    }

    pub(super) fn columnar(&self) -> bool {
        matches!(self.storage, Storage::Columns(_))
    }

    /// Payload bytes of an owned checked row, only for a view spanning the
    /// backing's full height. Sorting a small slice should not pin the
    /// excluded rows through an otherwise short-lived result.
    pub(super) fn full_columnar_row_bytes(&self) -> Option<usize> {
        let Storage::Columns(columns) = &self.storage else {
            return None;
        };
        if self.len() != columns.height
            || columns
                .values
                .iter()
                .any(|column| column.shared().is_some_and(SharedValues::has_hidden_prefix))
        {
            return None;
        }
        match self.schema.as_ref() {
            TableSchema::Named(fields) => fields.iter().try_fold(
                fields.len().checked_mul(size_of::<(Box<str>, V)>())?,
                |bytes, (field, _)| bytes.checked_add(field.len()),
            ),
            TableSchema::Positional(fields) => fields.len().checked_mul(size_of::<V>()),
        }
    }

    pub(super) fn slot(&self, field: &str) -> Option<usize> {
        field_slot(&self.schema, field).map(|(slot, _)| slot)
    }

    /// Recognise only a direct, unapplied projection; callers own fast-path admission.
    pub(super) fn projection_slot(&self, callback: &V) -> Option<usize> {
        let V::Fun(function) = callback else {
            return None;
        };
        if function.bound.is_some() {
            return None;
        }
        let Function::Projection(field, _) = &function.code else {
            return None;
        };
        self.slot(field)
    }

    pub(super) fn cell(&self, index: usize, slot: usize) -> Option<V> {
        let row = self.rows.index(index)?;
        match &self.storage {
            Storage::Columns(columns) => Some(columns.values.get(slot)?.value(row)),
            Storage::Rows { values: rows, .. } => match (rows.get(row)?, self.schema.as_ref()) {
                (V::Record(fields), TableSchema::Named(names)) => {
                    let key = &names.get(slot)?.0;
                    fields
                        .iter()
                        .find(|(name, _)| *name == key)
                        .map(|(_, v)| v.clone())
                }
                (V::Tuple(values), TableSchema::Positional(_)) => values.get(slot).cloned(),
                _ => None,
            },
        }
    }

    // Inspector/structural traversal only. This ephemeral row cannot escape
    // to the language or a user callback; use get_tracked for those paths.
    pub(super) fn get(&self, index: usize) -> Option<V> {
        let backing = self.rows.index(index)?;
        Some(match &self.storage {
            Storage::Rows { values: rows, .. } => rows.get(backing)?.clone(),
            Storage::Columns(columns) => match self.schema.as_ref() {
                TableSchema::Named(names) => V::Record(
                    names
                        .iter()
                        .zip(&columns.values)
                        .map(|((name, _), col)| (name.as_str().into(), col.value(backing)))
                        .collect(),
                ),
                TableSchema::Positional(_) => V::Tuple(
                    columns
                        .values
                        .iter()
                        .map(|col| col.value(backing))
                        .collect(),
                ),
            },
        })
    }

    /// Recover an owned checked row, separating a missing logical index
    /// from allocation failure. Column-derived row slots and labels retain
    /// their leases when a callback captures the record or extracts it.
    pub(super) fn get_tracked(&self, index: usize, span: Span) -> R<Option<V>> {
        let Some(row) = self.rows.index(index) else {
            return Ok(None);
        };
        match &self.storage {
            Storage::Rows { values } => Ok(values.get(row).cloned()),
            Storage::Columns(columns) => match self.schema.as_ref() {
                TableSchema::Named(fields) => SharedValues::try_named(
                    fields.len(),
                    fields.iter().map(|(name, _)| name.len()),
                    span,
                    fields
                        .iter()
                        .zip(&columns.values)
                        .map(|((name, _), col)| Ok((name.as_str().into(), col.value(row)))),
                )
                .map(|values| Some(V::named_record(values))),
                TableSchema::Positional(_) => SharedValues::try_collect(
                    columns.values.len(),
                    span,
                    columns.values.iter().map(|col| Ok(col.value(row))),
                )
                .map(|values| Some(V::Tuple(values))),
            },
        }
    }

    pub(super) fn iter_tracked(
        &self,
        span: Span,
    ) -> impl DoubleEndedIterator<Item = R<V>> + ExactSizeIterator + '_ {
        (0..self.len()).map(move |i| {
            self.get_tracked(i, span)?
                .ok_or_else(|| invariant(span, "missing logical table row"))
        })
    }

    pub(super) fn iter(&self) -> impl DoubleEndedIterator<Item = V> + ExactSizeIterator + '_ {
        (0..self.len()).map(|i| self.get(i).expect("checked logical row index"))
    }

    fn view(&self, rows: Selection) -> V {
        V::Table(Rc::new(Self {
            schema: self.schema.clone(),
            storage: self.storage.clone(),
            rows,
        }))
    }

    pub(super) fn sliced(&self, start: usize, end: usize) -> V {
        self.view(self.rows.slice(start, end))
    }

    pub(super) fn reversed(&self) -> V {
        self.view(Selection {
            reverse: !self.rows.reverse,
            ..self.rows.clone()
        })
    }

    pub(super) fn gather_tracked(&self, indices: resources::TrackedVec<usize>, span: Span) -> R<V> {
        let (rows, lease) = indices.into_parts();
        self.gather(rows, lease, span)
    }

    // Indices are checked in logical order, then rebased once into the
    // backing storage. Repeated filtering cannot create chains of maps.
    pub(super) fn gather(
        &self,
        mut indices: Vec<usize>,
        memory: resources::MemoryReservation,
        span: Span,
    ) -> R<V> {
        for index in &mut indices {
            *index = self
                .rows
                .index(*index)
                .ok_or_else(|| invariant(span, "invalid checked table selection index"))?;
        }
        Ok(self.view(Selection {
            len: indices.len(),
            offset: 0,
            reverse: false,
            indices: Some(Rc::new(Indices {
                values: indices,
                _memory: memory,
            })),
        }))
    }

    pub(super) fn project(&self, field: &str, span: Span) -> Option<R<V>> {
        let Storage::Columns(columns) = &self.storage else {
            return None;
        };
        let index = self.slot(field)?;
        let column = columns.values.get(index)?;
        if self.rows.identity(columns.height) {
            if let Some(shared) = column.shared() {
                return Some(Ok(V::Sequence(shared.clone())));
            }
        }
        Some(self.project_view(column, span))
    }

    fn project_view(&self, column: &Column, span: Span) -> R<V> {
        let cells = SharedValues::try_collect(
            self.len(),
            span,
            (0..self.len())
                .map(|i| Ok(column.value(self.rows.index(i).expect("checked column row index")))),
        )?;
        Ok(V::Sequence(cells))
    }

    pub(super) fn materialize_rows(&self, span: Span) -> R<SharedValues<V>> {
        if let Storage::Rows { values: rows, .. } = &self.storage {
            if self.rows.identity(rows.len()) {
                rows.track().map_err(|why| error(span, why))?;
                return Ok(rows.clone());
            }
        }
        SharedValues::try_collect(self.len(), span, self.iter_tracked(span))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir_eval::{exact_i128, repr, Domain, RuntimeOptions},
        types::{Prim, Type},
    };

    #[test]
    fn checked_field_lookup_matches_labels_and_bounds_positions() {
        let z = Type::Prim(Prim::Z);
        let n = Type::Prim(Prim::N);
        let named = TableSchema::Named(vec![("2".into(), z.clone()), ("key".into(), n.clone())]);
        let positional = TableSchema::Positional(vec![z.clone(), n.clone()]);

        assert_eq!(field_slot(&named, "2"), Some((0, &z)));
        assert_eq!(field_slot(&named, "key"), Some((1, &n)));
        assert_eq!(field_slot(&named, "1"), None);
        assert_eq!(field_slot(&positional, "1"), Some((0, &z)));
        assert_eq!(field_slot(&positional, "2"), Some((1, &n)));
        for invalid in ["0", "3", "-1", "key"] {
            assert_eq!(field_slot(&positional, invalid), None);
        }
    }

    fn table(value: &V) -> &Table {
        let V::Table(value) = value else {
            panic!("expected a table");
        };
        value
    }

    #[test]
    fn nominal_instance_checks_named_fields_without_reordering_the_live_schema() {
        let syntax = crate::parser::parse(
            "reading[~a] ::\n    key : z\n    note : ~a\ntext:#reading[s] := #[]\nnumber:#reading[n] := #[]\n",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let instance = |argument| {
            program.groups.iter().flatten().find_map(|def| {
                let Type::Table(row) = &def.scheme.ty else {
                    return None;
                };
                let (_, args) = row.nominal_parts()?;
                (args == [Type::Prim(argument)]).then_some(row.as_ref())
            })
        };
        let schema = Rc::new(TableSchema::Named(vec![
            ("note".into(), Type::Prim(Prim::S)),
            ("key".into(), Type::Prim(Prim::Z)),
        ]));
        let value = Table::from_rows(SharedValues::from([]), schema.clone());
        let table = table(&value);
        assert!(table.matches_empty_schema(program, instance(Prim::S).unwrap()));
        assert!(!table.matches_empty_schema(program, instance(Prim::N).unwrap()));
        assert!(Rc::ptr_eq(table.schema(), &schema));
    }

    fn column(name: &str, cells: &[i128]) -> (Box<str>, V) {
        (
            name.into(),
            V::Sequence(
                cells
                    .iter()
                    .map(|n| exact_i128(*n, Domain::Integer))
                    .collect(),
            ),
        )
    }

    #[test]
    fn ordered_column_input_and_steps_share_the_same_backing() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let originals = V::named_record(SharedValues::from([
            column("name", &[11, 12, 13, 14]),
            column("cost", &[21, 22, 23, 24]),
        ]));
        let schema = Rc::new(TableSchema::Named(vec![
            ("name".into(), Type::Prim(Prim::Z)),
            ("cost".into(), Type::Prim(Prim::Z)),
        ]));
        let value = Table::from_column_record(&originals, schema, Span::default())
            .expect("recognized checked columns")
            .ok()
            .expect("column storage");
        let t = table(&value);
        let Storage::Columns(backing) = &t.storage else {
            panic!("expected column storage");
        };
        let column = t.project("cost", Span::default()).unwrap().ok().unwrap();
        let V::Sequence(column) = column else {
            panic!("expected projected sequence");
        };
        assert!(SharedValues::ptr_eq(
            &column,
            backing.values[1].shared().unwrap()
        ));

        let reservation = resources::reserve_for::<usize>(3).unwrap();
        let gathered = t
            .gather(vec![3, 0, 2], reservation, Span::default())
            .ok()
            .unwrap();
        let reversed = table(&gathered).reversed();
        let cut = table(&reversed).sliced(1, 3);
        let t = table(&cut);
        let Storage::Columns(selected) = &t.storage else {
            panic!("expected selected column storage");
        };
        assert!(Rc::ptr_eq(backing, selected));
        assert_eq!(
            repr(&t.project("cost", Span::default()).unwrap().ok().unwrap()),
            "[21 24]",
        );
        assert_eq!(t.len(), 2);

        let renamed_schema = Rc::new(TableSchema::Named(vec![
            ("first".into(), Type::Prim(Prim::Z)),
            ("second".into(), Type::Prim(Prim::Z)),
        ]));
        let renamed = t
            .try_project_columns(renamed_schema, &["cost", "cost"])
            .expect("checked repeated projection");
        let Storage::Columns(renamed_columns) = &table(&renamed).storage else {
            panic!("projection must remain columnar");
        };
        assert!(Rc::ptr_eq(&renamed_columns.values[0], &backing.values[1]));
        assert!(Rc::ptr_eq(&renamed_columns.values[1], &backing.values[1]));
        assert_eq!(repr(&table(&renamed).cell(1, 1).unwrap()), "24");

        let zero = t
            .try_project_columns(Rc::new(TableSchema::Named(vec![])), &[])
            .expect("checked zero-field projection");
        assert_eq!(table(&zero).len(), 2);
        assert_eq!(repr(&zero), "#[{} {}]");
    }

    #[test]
    fn from_rows_preserves_height_without_columns_and_row_order_fallback() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let empty = V::named_record(SharedValues::from([]));
        let zero_width = Table::from_checked_rows(
            [empty.clone(), empty].into(),
            Rc::new(TableSchema::Named(vec![])),
        );
        assert!(table(&zero_width).columnar());
        assert_eq!(table(&zero_width).len(), 2);
        assert_eq!(repr(&zero_width), "#[{} {}]");
        assert_eq!(
            repr(&V::Sequence(
                table(&zero_width)
                    .materialize_rows(Span::default())
                    .ok()
                    .unwrap()
            )),
            "[{} {}]"
        );

        let row = V::named_record(SharedValues::from([
            ("b".into(), exact_i128(2, Domain::Integer)),
            ("a".into(), exact_i128(1, Domain::Integer)),
        ]));
        let schema = Rc::new(TableSchema::Named(vec![
            ("a".into(), Type::Prim(Prim::Z)),
            ("b".into(), Type::Prim(Prim::Z)),
        ]));
        let fallback = Table::from_checked_rows(SharedValues::from([row]), schema);
        assert!(!table(&fallback).columnar());
        assert_eq!(repr(&table(&fallback).get(0).unwrap()), "{b := 2; a := 1}");
    }

    #[test]
    fn reference_mode_keeps_row_storage() {
        let _scope = resources::enter(RuntimeOptions {
            optimize: false,
            ..RuntimeOptions::default()
        })
        .unwrap();
        let row = V::Tuple(SharedValues::from([exact_i128(5, Domain::Integer)]));
        let value = Table::from_checked_rows(
            [row].into(),
            Rc::new(TableSchema::Positional(vec![Type::Prim(Prim::Z)])),
        );
        assert!(!table(&value).columnar());
    }
}

#[cfg(test)]
mod resource_tests {
    use super::*;
    #[test]
    fn row_sequence_outlives_the_precharged_table_without_losing_its_lease() {
        let _scope = resources::enter(Default::default()).unwrap();
        let start = resources::available_memory();
        let row: V = V::Tuple([V::Unit].into());
        let bytes = size_of::<V>();
        let table = Table::from_rows_tracked(
            vec![row],
            Rc::new(TableSchema::Positional(vec![Type::Prim(
                crate::types::Prim::Unit,
            )])),
            vec![resources::reserve(bytes).unwrap()],
        );
        let V::Table(table) = table else {
            unreachable!()
        };
        let extracted = table
            .materialize_rows(Span::default())
            .unwrap_or_else(|_| panic!("row extraction"));
        let sliced = table.sliced(0, 1);
        drop(table);
        drop(sliced);
        extracted.track().unwrap();
        assert_eq!(resources::available_memory(), start - bytes);
        drop(extracted);
        assert_eq!(resources::available_memory(), start);
    }

    #[test]
    fn extracted_row_keeps_only_its_own_slots_and_labels_after_table_and_views_drop() {
        use super::super::{exact_i128, Domain, ResourcePolicy, RuntimeOptions};
        use crate::types::Prim;

        for columnar in [true, false] {
            let _scope = resources::enter(RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: 16 * 1024,
                    ..Default::default()
                },
                optimize: columnar,
            })
            .unwrap();
            let start = resources::available_memory();
            let schema = Rc::new(TableSchema::Named(vec![(
                "long_label".into(),
                Type::Prim(Prim::Z),
            )]));
            let scalar = |i| exact_i128(i, Domain::Integer);
            let span = Span::default();
            let value = if columnar {
                Table::from_checked_cells(schema, 2, |row, _| Ok::<_, ()>(scalar(row as i128)))
                    .unwrap()
                    .unwrap()
            } else {
                let rows = SharedValues::try_collect(
                    2,
                    span,
                    (0..2).map(|row| {
                        SharedValues::try_named(
                            1,
                            ["long_label".len()].into_iter(),
                            span,
                            [Ok(("long_label".into(), scalar(row)))],
                        )
                        .map(V::named_record)
                    }),
                )
                .ok()
                .unwrap();
                Table::try_from_rows(rows, schema, span).ok().unwrap()
            };
            let V::Table(table) = value else {
                panic!("expected checked table")
            };
            assert_eq!(table.columnar(), columnar);
            let V::Table(view) = table.reversed() else {
                panic!("expected table view")
            };
            let row = view.get_tracked(0, span).ok().flatten().unwrap();
            let expected = size_of::<(Box<str>, V)>() + "long_label".len();
            assert!(view.get_tracked(2, span).ok().unwrap().is_none());
            assert_eq!(super::super::repr(&row), "{long_label := 1}");
            drop(table);
            drop(view);
            assert_eq!(resources::available_memory(), start - expected);
            let alias = row.clone();
            assert_eq!(resources::available_memory(), start - expected);
            // An extracted column-record lease is not a synthetic empty row
            // or a missing index: it participates in the next admission.
            assert!(resources::reserve(start - expected + 1).is_err());
            drop(row);
            assert_eq!(resources::available_memory(), start - expected);
            drop(alias);
            assert_eq!(resources::available_memory(), start);
        }
    }

    #[test]
    fn row_reification_preserves_resource_failure_not_missing_index() {
        use super::super::{ResourcePolicy, RuntimeOptions};
        let _scope = resources::enter(RuntimeOptions {
            resources: ResourcePolicy {
                max_memory: 1024,
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
        let schema = Rc::new(TableSchema::Positional(vec![Type::Prim(
            crate::types::Prim::Z,
        )]));
        let table = Table::from_checked_cells(schema, 2, |row, _| {
            Ok::<_, ()>(super::super::exact_i128(
                row as i128,
                super::super::Domain::Integer,
            ))
        })
        .unwrap()
        .unwrap();
        let V::Table(table) = table else {
            panic!("expected checked table")
        };
        let span = Span::default();
        let lease = resources::reserve(resources::available_memory()).unwrap();
        assert!(table.get_tracked(10, span).ok().unwrap().is_none());
        let Err(problem) = table.get_tracked(1, span) else {
            panic!("row lease should fail")
        };
        assert!(problem
            .into_error()
            .to_string()
            .contains("tracked runtime memory limit"));
        drop(lease);
        assert!(table.get_tracked(1, span).ok().unwrap().is_some());
    }

    #[test]
    fn generic_dense_form_reuses_the_original_aggregate_lease() {
        let _scope = resources::enter(crate::hir_eval::RuntimeOptions {
            optimize: false,
            ..Default::default()
        })
        .unwrap();
        let start = resources::available_memory();
        let cells = SharedValues::try_build(2, [Ok(V::Unit), Ok(V::Unit)], |why| why).unwrap();
        let cells_copy = cells.clone();
        let dense = crate::hir_eval::array::Dense::pack(Rc::from([2]), cells, Span::default())
            .unwrap_or_else(|_| panic!("array construction"));
        drop(cells_copy);
        assert_eq!(resources::available_memory(), start - 2 * size_of::<V>());
        drop(dense);
        assert_eq!(resources::available_memory(), start);
    }
}
