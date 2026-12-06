//! Validate the structural and nominal types accepted by the JSON decoder.
use super::{NominalId, Prim, Type};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct DecodeState {
    active: HashMap<NominalId, Type>,
    proven: HashSet<Type>,
}

pub(crate) fn json_decodable(
    ty: &Type,
    resolve: impl Fn(&Type) -> Option<Type>,
    fields: impl Fn(&Type) -> Option<Vec<(String, Type)>>,
) -> bool {
    DecodeState::default().check(ty, &resolve, &fields)
}

impl DecodeState {
    fn check(
        &mut self,
        ty: &Type,
        resolve: &impl Fn(&Type) -> Option<Type>,
        fields: &impl Fn(&Type) -> Option<Vec<(String, Type)>>,
    ) -> bool {
        use Prim::*;
        let Some(ty) = resolve(ty) else {
            return false;
        };
        match ty {
            Type::Prim(N | Z | Q | D | B | S | C | Unit) => true,
            Type::Optional(item) => {
                !matches!(item.as_ref(), Type::Optional(_) | Type::Prim(Unit))
                    && self.check(&item, resolve, fields)
            }
            Type::Seq(item) => self.check(&item, resolve, fields),
            Type::Tuple(items) => items.iter().all(|item| self.check(item, resolve, fields)),
            Type::Record(row) => {
                row.tail.is_none()
                    && row
                        .fields
                        .iter()
                        .all(|(_, field)| self.check(field, resolve, fields))
            }
            ty => {
                let Some((owner, _)) = ty.nominal_parts() else {
                    return false;
                };
                if self.proven.contains(&ty) {
                    return true;
                }
                if let Some(previous) = self.active.get(owner) {
                    // Prove regular back-edges once. Finite nesting of a
                    // nominal application descends into a previous subterm.
                    if previous == &ty {
                        return true;
                    }
                    if previous
                        .find_map(|item| (item == &ty).then_some(()))
                        .is_none()
                    {
                        return false;
                    }
                }
                let previous = self.active.insert(owner.clone(), ty.clone());
                let valid = fields(&ty).is_some_and(|fields_types| {
                    fields_types
                        .iter()
                        .all(|(_, field)| self.check(field, resolve, fields))
                });
                if let Some(previous) = previous {
                    self.active.insert(owner.clone(), previous);
                } else {
                    self.active.remove(owner);
                }
                if valid {
                    self.proven.insert(ty);
                }
                valid
            }
        }
    }
}
