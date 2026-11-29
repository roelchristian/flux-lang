//! Shared contracts for checked, parser-generated text operations.
use crate::types::{Prim, Type};

/// The NUL prefix cannot be authored as a Flux callable name.
pub(crate) const RENDER_SCALAR: &str = "\0textus.scalar";

pub(crate) fn scalar(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Prim(
            Prim::N
                | Prim::Z
                | Prim::Q
                | Prim::D
                | Prim::R
                | Prim::B
                | Prim::S
                | Prim::C
                | Prim::Unit
                | Prim::Cx
        )
    )
}
