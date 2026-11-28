//! Sealed type identity for a same-type field accessor.
use super::{NominalId, Type};

const LENS: usize = usize::MAX - 129;

impl Type {
    pub(crate) fn lens(root: Type, focus: Type) -> Self {
        Self::Applied(
            NominalId {
                id: LENS,
                name: "lens".into(),
            },
            vec![root, focus],
        )
    }

    pub(crate) fn lens_parts(&self) -> Option<(&Type, &Type)> {
        match self {
            Self::Applied(id, args) if id.id == LENS && id.name == "lens" => {
                let [root, focus] = args.as_slice() else {
                    return None;
                };
                Some((root, focus))
            }
            _ => None,
        }
    }
}
