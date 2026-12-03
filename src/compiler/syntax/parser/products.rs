//! Counted sequence product syntax; both spellings share checked tuple lowering.
use super::{originated, Expr, Origin};
use std::ops::Range;

pub(super) struct ProductForm {
    pub(super) operation: &'static str,
    pub(super) width: usize,
    pub(super) span: Range<usize>,
    pub(super) end: usize,
}

impl ProductForm {
    pub(super) fn call(&self, sources: Vec<Expr>, origins: &mut Vec<Origin>) -> Expr {
        let sources = originated(Expr::Tuple(sources), None, origins);
        Expr::Call(self.operation.into(), vec![sources])
    }

    pub(super) fn reference(&self, origins: &mut Vec<Origin>) -> Expr {
        let names: Vec<_> = (0..self.width).map(|i| format!("\0product:{i}")).collect();
        let sources = names
            .iter()
            .map(|name| originated(Expr::Name(name.clone()), None, origins))
            .collect();
        let body = self.call(sources, origins);
        let body = originated(body, Some(self.span.clone()), origins);
        Expr::Lambda(names, Box::new(body))
    }
}
