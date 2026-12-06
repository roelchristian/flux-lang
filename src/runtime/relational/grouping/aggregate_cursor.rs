//! Stable partition and summary buffers shared by eager and deferred grouping.
use super::*;
use crate::hir_eval::invariant;

pub(in crate::hir_eval) enum PartitionStart {
    Keys(PartitionKeys),
    Ready(PartitionedRows),
}

enum KeyRows {
    Table {
        source: Rc<Table>,
        groups: TableGrouping,
    },
    Sequence {
        source: SharedValues<V>,
        groups: Ordered<GroupRows>,
        next: usize,
    },
}

pub(in crate::hir_eval) struct PartitionKeys {
    rows: KeyRows,
    span: Span,
}

impl PartitionKeys {
    pub(in crate::hir_eval) fn start(
        eval: &mut Eval<'_>,
        key: &V,
        source: &Collection,
        span: Span,
    ) -> R<PartitionStart> {
        admit_height(source.len(), span)?;
        let rows = match source {
            Collection::Table(source) => {
                if let Some(groups) = planned_table_groups(eval, key, source, span)? {
                    eval.charge_work(source.len(), span)?;
                    return Ok(PartitionStart::Ready(PartitionedRows {
                        groups,
                        source: Some(source.clone()),
                    }));
                }
                KeyRows::Table {
                    source: source.clone(),
                    groups: TableGrouping::new(source.len(), false, span)?,
                }
            }
            Collection::Sequence(source) => {
                cancellation::checkpoint(span)?;
                KeyRows::Sequence {
                    source: source.clone(),
                    groups: Ordered::new(),
                    next: 0,
                }
            }
        };
        Ok(PartitionStart::Keys(Self { rows, span }))
    }

    pub(in crate::hir_eval) fn next(&self) -> R<Option<V>> {
        match &self.rows {
            KeyRows::Table { source, groups } => {
                let index = groups.membership.items.len();
                if index == source.len() {
                    return Ok(None);
                }
                source
                    .get_tracked(index, self.span)?
                    .map(Some)
                    .ok_or_else(|| invariant(self.span, "checked group table row is absent"))
            }
            KeyRows::Sequence { source, next, .. } => Ok(source.get(*next).cloned()),
        }
    }

    pub(in crate::hir_eval) fn accept(&mut self, key: V) -> R<()> {
        match &mut self.rows {
            KeyRows::Table { groups, .. } => groups.insert(key, self.span),
            KeyRows::Sequence {
                source,
                groups,
                next,
            } => {
                let row = source
                    .get(*next)
                    .ok_or_else(|| invariant(self.span, "checked group sequence row is absent"))?;
                let index = groups.bucket(key, || GroupRows::Values(Tracked::new()), self.span)?;
                let GroupRows::Values(items) = &mut groups.entries.items[index].1 else {
                    unreachable!("sequence groups retain their values");
                };
                items.push(row.clone(), self.span)?;
                *next += 1;
                Ok(())
            }
        }
    }

    pub(in crate::hir_eval) fn finish(self) -> R<PartitionedRows> {
        let (groups, source) = match self.rows {
            KeyRows::Table { source, groups } => (groups.finish(&source, self.span)?, Some(source)),
            KeyRows::Sequence { groups, .. } => (groups.into_entries(), None),
        };
        Ok(PartitionedRows { groups, source })
    }
}

pub(in crate::hir_eval) struct PartitionedRows {
    groups: Groups,
    source: Option<Rc<Table>>,
}

impl PartitionedRows {
    pub(in crate::hir_eval) fn dictionary(self, span: Span) -> R<V> {
        let layout = self.source.as_ref().map(|table| table.schema());
        Ok(V::Dict(SharedValues::try_collect(
            self.groups.items.len(),
            span,
            self.groups
                .items
                .into_iter()
                .map(|(key, rows)| Ok((key, rows.wrap(layout.cloned())))),
        )?))
    }

    pub(in crate::hir_eval) fn summaries(
        self,
        target: Rc<TableSchema>,
        span: Span,
    ) -> R<AggregateSummaries> {
        Ok(AggregateSummaries {
            output: Tracked::exact(self.groups.items.len(), span)?,
            groups: self.groups.items.into_iter(),
            _groups_memory: self.groups.memory,
            source: self.source.as_ref().map(|table| table.schema().clone()),
            target,
        })
    }
}

pub(in crate::hir_eval) struct AggregateGroup(GroupRows);

pub(in crate::hir_eval) struct AggregateSummaries {
    groups: std::vec::IntoIter<(V, GroupRows)>,
    _groups_memory: Vec<MemoryReservation>,
    source: Option<Rc<TableSchema>>,
    target: Rc<TableSchema>,
    output: Tracked<V>,
}

impl AggregateSummaries {
    pub(in crate::hir_eval) fn next(&mut self) -> Option<(V, AggregateGroup)> {
        self.groups
            .next()
            .map(|(key, rows)| (key, AggregateGroup(rows)))
    }

    pub(in crate::hir_eval) fn table(&self, group: AggregateGroup) -> V {
        group.0.wrap(self.source.clone())
    }

    pub(in crate::hir_eval) fn accept(&mut self, row: V) {
        self.output.items.push(row);
    }

    pub(in crate::hir_eval) fn accept_keyed(&mut self, key: V, summary: V, span: Span) -> R<()> {
        self.accept(V::named_record(SharedValues::try_collect(
            2,
            span,
            [Ok(("key".into(), key)), Ok(("summary".into(), summary))],
        )?));
        Ok(())
    }

    pub(in crate::hir_eval) fn finish(self) -> V {
        Table::from_rows_tracked(self.output.items, self.target, self.output.memory)
    }
}
