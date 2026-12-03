//! Admission-time classification of callable evidence slots.
use crate::types::{ConstructorHead, Prim, Type};

/// Keep each activation's compact ID in one u32: five six-bit
/// positions, each containing a four-bit type ID and a two-bit head ID.
const INPUT_WIDTH: usize = 4;
const PAYLOAD_BITS: usize = 4;
const SLOT_BITS: usize = PAYLOAD_BITS + 2;
const TYPE_MASK: u32 = 0xf;
const HEAD_MASK: u32 = 0x3;

#[derive(Clone, Copy)]
pub(crate) enum EvidencePlan {
    /// None of the checked signature's parts can contribute lexical evidence.
    Closed,
    Compact(EvidenceSlots),
    Structural,
}

#[derive(Clone, Copy, Default)]
enum Slot {
    #[default]
    Closed,
    Type(u32),
    Context {
        head: u32,
        payload: Option<u32>,
    },
}

impl Slot {
    fn from_type(ty: &Type) -> Option<Self> {
        Some(match ty {
            Type::Prim(_) => Self::Closed,
            Type::Var(id) => Self::Type(*id),
            Type::ApplyCtor(head, payload) => Self::Context {
                head: *head,
                payload: match payload.as_ref() {
                    Type::Prim(_) => None,
                    Type::Var(id) => Some(*id),
                    _ => return None,
                },
            },
            _ => return None,
        })
    }

    fn encode(self, ty: &Type) -> Option<u32> {
        fn encode_type(ty: &Type) -> Option<u32> {
            let Type::Prim(ty) = ty else { return None };
            Some(primitive_type_id(*ty))
        }
        match self {
            Self::Closed => Some(0),
            Self::Type(_) => encode_type(ty),
            Self::Context { payload, .. } => {
                // These heads carry no nominal identity or fixed error
                // argument. Those with either use the structural fitter.
                let (head, item) = match ty {
                    Type::Optional(item) => (1, item),
                    Type::Seq(item) => (2, item),
                    Type::Action(item) => (3, item),
                    _ => return None,
                };
                if matches!(item.as_ref(), Type::Constructor(_)) {
                    return None;
                }
                let item = if payload.is_some() {
                    encode_type(item)?
                } else {
                    0
                };
                Some((head << PAYLOAD_BITS) | item)
            }
        }
    }

    fn type_variable(self) -> Option<u32> {
        match self {
            Self::Closed => None,
            Self::Type(id) => Some(id),
            Self::Context { payload, .. } => payload,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct EvidenceSlots {
    slots: [Slot; INPUT_WIDTH + 1],
}

impl EvidencePlan {
    pub(crate) fn checked(declared: &Type, arity: usize) -> Self {
        if declared.find_map(Type::variable_id).is_none() {
            return Self::Closed;
        }
        let mut current = declared;
        let mut slots = [Slot::default(); INPUT_WIDTH + 1];
        let Some(inputs) = slots[..INPUT_WIDTH].get_mut(..arity) else {
            return Self::Structural;
        };
        for input in inputs {
            let Type::Fun(formal, rest) = current else {
                return Self::Structural;
            };
            let Some(slot) = Slot::from_type(formal) else {
                return Self::Structural;
            };
            *input = slot;
            current = rest;
        }
        let Some(output) = Slot::from_type(current) else {
            return Self::Structural;
        };
        slots[INPUT_WIDTH] = output;
        Self::Compact(EvidenceSlots { slots })
    }
}

/// A declaration-local, canonical witness encoding. Zero denotes no witness
/// in a position; IDs are valid only with the layout that encoded them.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) struct EvidenceId(u32);

impl EvidenceSlots {
    pub(crate) fn encode(&self, inputs: &[Type], output: Option<&Type>) -> Option<EvidenceId> {
        let mut packed = 0;
        let slots = self.slots[..INPUT_WIDTH].get(..inputs.len())?;
        for (i, (slot, actual)) in slots.iter().zip(inputs).enumerate() {
            packed |= slot.encode(actual)? << (SLOT_BITS * i);
        }
        if let Some(actual) = output {
            packed |= self.slots[INPUT_WIDTH].encode(actual)? << (SLOT_BITS * INPUT_WIDTH);
        }
        Some(EvidenceId(packed))
    }

    fn find(
        &self,
        evidence: EvidenceId,
        mut select: impl FnMut(Slot, u32) -> Option<u32>,
    ) -> Option<u32> {
        // Match the structural fitter: the first available actual witness
        // for a repeated slot wins, including across input/result positions.
        self.slots
            .iter()
            .copied()
            .enumerate()
            .find_map(|(i, slot)| {
                let encoded = evidence.0 >> (SLOT_BITS * i);
                select(slot, encoded).filter(|id| *id != 0)
            })
    }

    pub(crate) fn resolve(&self, evidence: EvidenceId, variable: u32) -> Option<Prim> {
        primitive_of_type_id(self.find(evidence, |slot, encoded| {
            (slot.type_variable() == Some(variable)).then_some(encoded & TYPE_MASK)
        })?)
    }

    pub(crate) fn head(
        &self,
        evidence: EvidenceId,
        variable: u32,
    ) -> Option<&'static ConstructorHead> {
        let id = self.find(evidence, |slot, encoded| {
            matches!(slot, Slot::Context { head, .. } if head == variable)
                .then_some((encoded >> PAYLOAD_BITS) & HEAD_MASK)
        })?;
        Some(match id {
            1 => &ConstructorHead::Optional,
            2 => &ConstructorHead::Seq,
            3 => &ConstructorHead::Action,
            _ => return None,
        })
    }
}

impl EvidenceId {
    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }
}

fn primitive_type_id(value: Prim) -> u32 {
    use Prim::*;
    match value {
        N => 1,
        Z => 2,
        Q => 3,
        D => 4,
        R => 5,
        B => 6,
        S => 7,
        C => 8,
        Unit => 9,
        Cx => 10,
    }
}

fn primitive_of_type_id(id: u32) -> Option<Prim> {
    use Prim::*;
    Some(match id {
        1 => N,
        2 => Z,
        3 => Q,
        4 => D,
        5 => R,
        6 => B,
        7 => S,
        8 => C,
        9 => Unit,
        10 => Cx,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{NominalId, Row};

    fn fun(input: Type, output: Type) -> Type {
        Type::Fun(Box::new(input), Box::new(output))
    }

    #[test]
    fn compact_ids_round_trip_distinct_primitive_and_result_slots() {
        use Prim::*;
        let primitive = Type::Prim;
        let EvidencePlan::Compact(plan) =
            EvidencePlan::checked(&fun(Type::Var(0), fun(Type::Var(1), Type::Var(2))), 2)
        else {
            panic!("scalar plan missing");
        };
        let domains = [N, Z, Q, D, R, B, S, C, Unit, Cx];
        for first in domains {
            for second in domains {
                for result in domains {
                    let packed = plan
                        .encode(
                            &[primitive(first), primitive(second)],
                            Some(&primitive(result)),
                        )
                        .unwrap();
                    assert_eq!(plan.resolve(packed, 0), Some(first));
                    assert_eq!(plan.resolve(packed, 1), Some(second));
                    assert_eq!(plan.resolve(packed, 2), Some(result));
                    assert!(!packed.is_empty());
                }
            }
        }
        assert!(plan.encode(&[Type::Var(6), primitive(R)], None).is_none());
        let packed = plan.encode(&[primitive(R), primitive(R)], None).unwrap();
        assert_eq!(plan.resolve(packed, 2), None);
    }

    #[test]
    fn closed_row_and_constructor_signatures_keep_their_correct_path() {
        let z = Type::Prim(Prim::Z);
        let record = |tail| {
            Type::Record(Row {
                fields: vec![("value".into(), z.clone())],
                tail,
            })
        };
        assert!(matches!(
            EvidencePlan::checked(&fun(record(None), z.clone()), 1),
            EvidencePlan::Closed
        ));
        assert!(matches!(
            EvidencePlan::checked(&fun(record(Some(1)), z.clone()), 1),
            EvidencePlan::Structural
        ));
        let head = ConstructorHead::NamedFixed(Box::new(crate::types::FixedNominalHead {
            owner: NominalId {
                id: 2,
                name: "fixed".into(),
            },
            position: 0,
            fixed: vec![Type::Var(2)],
        }));
        assert!(matches!(
            EvidencePlan::checked(&fun(Type::Constructor(Box::new(head)), z), 1),
            EvidencePlan::Structural
        ));
    }

    #[test]
    fn compact_builtin_heads_round_trip_without_aliasing_structural_heads() {
        let var = Type::Var(3);
        let template = Type::ApplyCtor(2, Box::new(var.clone()));
        let EvidencePlan::Compact(plan) =
            EvidencePlan::checked(&fun(template.clone(), template), 1)
        else {
            panic!("compact constructor plan missing");
        };
        let payload = Type::Prim(Prim::Z);
        for (actual, expected) in [
            (
                Type::Optional(Box::new(payload.clone())),
                &ConstructorHead::Optional,
            ),
            (Type::Seq(Box::new(payload.clone())), &ConstructorHead::Seq),
            (
                Type::Action(Box::new(payload.clone())),
                &ConstructorHead::Action,
            ),
        ] {
            let id = plan.encode(&[actual], None).unwrap();
            assert_eq!(plan.head(id, 2), Some(expected));
            assert_eq!(plan.resolve(id, 3), Some(Prim::Z));
            assert_eq!(plan.resolve(id, 2), None);
        }
        let fixed_error = Type::Result(Box::new(payload), Box::new(Type::Prim(Prim::S)));
        assert!(plan.encode(&[fixed_error], None).is_none());
    }

    #[test]
    fn repeated_formals_keep_the_original_first_witness() {
        let var = Type::Var(3);
        let EvidencePlan::Compact(plan) =
            EvidencePlan::checked(&fun(var.clone(), fun(var.clone(), var)), 2)
        else {
            panic!("scalar plan missing");
        };
        let input = [Type::Prim(Prim::Z), Type::Prim(Prim::R)];
        let packed = plan.encode(&input, Some(&Type::Prim(Prim::B))).unwrap();
        assert_eq!(plan.resolve(packed, 3), Some(Prim::Z));
    }
}
