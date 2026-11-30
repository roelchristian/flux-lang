//! Rectangular dense literals share the checked shape/element plan of `#*`.
use super::{originated, Expr, Origin, PResult, Parser};
use crate::core::shape::MAX_RANK;

impl Parser {
    /// An unparenthesised '[' inside a dense literal denotes a structural
    /// row. Parenthesize a sequence-valued cell to keep it a single cell.
    pub(super) fn dense_literal<T>(
        &mut self,
        depth: usize,
        cells: &mut Vec<T>,
        cell: &mut impl FnMut(&mut Self) -> PResult<T>,
    ) -> PResult<Vec<usize>> {
        if depth >= MAX_RANK {
            return self.err("dense array literal rank exceeds 16");
        }
        let rows = self.peek() == "[";
        let mut row_shape = None;
        let mut count = 0usize;
        while !self.eat("]") {
            if rows != (self.peek() == "[") {
                return self.err("dense array literal cannot mix rows and cells at one depth");
            }
            if rows {
                self.expect("[")?;
                let shape = self.dense_literal(depth + 1, cells, cell)?;
                match &row_shape {
                    Some(expected) if expected != &shape => {
                        return self.err("ragged dense array literal: row shapes must match");
                    }
                    None => row_shape = Some(shape),
                    _ => {}
                }
            } else {
                cells.push(cell(self)?);
            }
            count += 1;
        }
        let mut shape = vec![count];
        shape.extend(row_shape.unwrap_or_default());
        Ok(shape)
    }
}

pub(super) fn lower(
    shape: Vec<usize>,
    cells: Vec<Expr>,
    cell_origins: Vec<Origin>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let dimensions = shape
        .into_iter()
        .map(|extent| originated(Expr::Num(format!("{extent}n")), None, origins))
        .collect();
    let dimensions = originated(Expr::Array(dimensions), None, origins);
    origins.extend(cell_origins);
    let elements = originated(Expr::Array(cells), None, origins);
    Expr::Call("#*".into(), vec![dimensions, elements])
}
