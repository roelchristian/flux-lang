//! Collection and callback equations for counted aligned application.
use super::super::{function, s, Engine, R};
use crate::types::Type;

impl Engine<'_> {
    pub(super) fn aligned_signature(
        &mut self,
        sources: &Type,
        want: Option<&Type>,
    ) -> R<(Type, Type)> {
        let Type::Tuple(sources) = self.resolve(sources)? else {
            return Err(self.err("aligned application expects checked collection operands"));
        };
        if !(2..=crate::core::applicatio::MAX_ALIGNED_WIDTH).contains(&sources.len()) {
            return Err(self.err("aligned application expects between 2 and 63 collections"));
        }
        let output = want.map(|ty| self.resolve(ty)).transpose()?;
        let dense = sources.iter().any(|ty| ty.array_element().is_some())
            || (!sources.iter().any(|ty| matches!(ty, Type::Seq(_)))
                && output.as_ref().and_then(Type::array_element).is_some());
        let collection = if dense { Type::dense_array } else { s };
        let mut items = Vec::with_capacity(sources.len());
        for source in sources {
            let item = match source {
                Type::Seq(item) if !dense => *item,
                Type::Var(_) => {
                    let item = self.cx.fresh();
                    self.unify(&source, &collection(item.clone()))?;
                    item
                }
                ref ty if dense && ty.array_element().is_some() => {
                    ty.array_element().expect("checked above").clone()
                }
                _ => {
                    return Err(self.err(
                        "aligned application requires either all sequences or all dense arrays",
                    ))
                }
            };
            items.push(item);
        }
        let item = match output {
            Some(Type::Seq(item)) if !dense => *item,
            Some(ty) if dense && ty.array_element().is_some() => {
                ty.array_element().expect("checked above").clone()
            }
            _ => self.cx.fresh(),
        };
        let callback = function(items.into_iter(), item.clone());
        Ok((callback, collection(item)))
    }
}
