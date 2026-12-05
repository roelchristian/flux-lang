//! Move-only grouping and summary state shared with the VM query driver.
use super::*;
use crate::hir_eval::invariant;

pub(in crate::hir_eval) enum AggregateStart {
    Keys(AggregateKeys),
    Summaries(AggregateSummaries),
}

pub(in crate::hir_eval) struct AggregateKeys {
    source: Rc<Table>,
    target: Rc<TableSchema>,
    grouping: TableGrouping,
    span: Span,
}

impl AggregateKeys {
    pub(in crate::hir_eval) fn start(
        eval: &mut Eval<'_>,
        key: &V,
        source: Rc<Table>,
        target: Rc<TableSchema>,
        span: Span,
    ) -> R<AggregateStart> {
        admit_height(source.len(), span)?;
        if let Some(groups) = planned_table_groups(eval, key, &source, span)? {
            eval.charge_work(source.len(), span)?;
            return Ok(AggregateStart::Summaries(AggregateSummaries::new(
                &source, target, groups, span,
            )?));
        }
        Ok(AggregateStart::Keys(Self {
            grouping: TableGrouping::new(source.len(), false, span)?,
            source,
            target,
            span,
        }))
    }

    pub(in crate::hir_eval) fn next(&self) -> R<Option<V>> {
        let index = self.grouping.membership.items.len();
        if index == self.source.len() {
            return Ok(None);
        }
        self.source
            .get_tracked(index, self.span)?
            .map(Some)
            .ok_or_else(|| invariant(self.span, "checked group table row is absent"))
    }

    pub(in crate::hir_eval) fn accept(&mut self, key: V) -> R<()> {
        self.grouping.insert(key, self.span)
    }

    pub(in crate::hir_eval) fn finish(self) -> R<AggregateSummaries> {
        let groups = self.grouping.finish(&self.source, self.span)?;
        AggregateSummaries::new(&self.source, self.target, groups, self.span)
    }
}

pub(in crate::hir_eval) struct AggregateGroup(GroupRows);

pub(in crate::hir_eval) struct AggregateSummaries {
    groups: std::vec::IntoIter<(V, GroupRows)>,
    _groups_memory: Vec<MemoryReservation>,
    source: Rc<TableSchema>,
    target: Rc<TableSchema>,
    output: Tracked<V>,
}

impl AggregateSummaries {
    fn new(table: &Table, target: Rc<TableSchema>, groups: Groups, span: Span) -> R<Self> {
        Ok(Self {
            output: Tracked::exact(groups.items.len(), span)?,
            groups: groups.items.into_iter(),
            _groups_memory: groups.memory,
            source: table.schema().clone(),
            target,
        })
    }

    pub(in crate::hir_eval) fn next(&mut self) -> Option<(V, AggregateGroup)> {
        self.groups
            .next()
            .map(|(key, rows)| (key, AggregateGroup(rows)))
    }

    pub(in crate::hir_eval) fn table(&self, group: AggregateGroup) -> V {
        group.0.wrap(Some(self.source.clone()))
    }

    pub(in crate::hir_eval) fn accept(&mut self, row: V) {
        self.output.items.push(row);
    }

    pub(in crate::hir_eval) fn finish(self) -> V {
        Table::from_rows_tracked(self.output.items, self.target, self.output.memory)
    }
}
