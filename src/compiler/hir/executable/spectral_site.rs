//! Matrix-free spectral demand may own only a callback whose exact checked
//! body stays inside this executable image. A callable type alone does not
//! establish callback ownership.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SpectralSite {
    pub(crate) origin: ExprId,
    pub(crate) callback: FunctionId,
}

impl SpectralSite {
    pub(crate) const WIDTH: usize = 4;

    pub(super) fn supports(op: CoreOp) -> bool {
        op == CoreOp::LinEigshApply
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        bindings: &captura::CapturaBindings,
        owner: impl FnOnce(ExprId) -> Option<FunctionId>,
    ) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [_, _, callback, _] = call.operands() else {
            return None;
        };
        let spec = crate::builtins::for_operation(call.operation())?;
        let algebra = spec.algebra_signature()?;
        let node = source.node(origin);
        if !Self::supports(call.operation())
            || call.lift().is_some()
            || call.schema().is_some()
            || !matches!(&node.evidence, Some(Operation::Builtin(name))
                if crate::builtins::lookup(name).and_then(|entry| entry.op) == Some(call.operation()))
            || spec.arity != Self::WIDTH
            || algebra.inputs.len() != Self::WIDTH
            || spec.effect != crate::builtins::Effect::Pure
            || spec.availability != crate::builtins::Availability::Runtime
            || call.result() != &node.ty
        {
            return None;
        }
        // Reuse the canonical checked operand and result contracts, including
        // closed options, the real vector callback, and nominal linerr identity.
        let unit = Type::Prim(Prim::Unit);
        if !algebra
            .inputs
            .iter()
            .zip(call.operands())
            .all(|(parameter, id)| parameter.admits(&unit, &source.node(*id).ty))
            || !algebra.admits_output(&unit, call.result())
        {
            return None;
        }
        let signature = &source.node(*callback).ty;
        let flow = bindings.flow(source, *callback)?;
        let descriptor = source.callable_descriptor(flow.body)?;
        if flow.arity != 1
            || flow.bound != 0
            || &descriptor.declared != signature
            || descriptor.shape_contract.is_some()
            || descriptor.open_rows
            || !matches!(descriptor.evidence, super::super::EvidencePlan::Closed)
        {
            return None;
        }
        Some(Self {
            origin,
            callback: owner(flow.body)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, semantic};

    const SOURCE: &str = r#"
<< lin
callback(x:array[r]):array[r] := x
solver(n:n):.{ values:array[r], vectors:array[r], residuals:array[r], iterations:n }^linerr := lin.eigsh_apply n 1n &callback .{ basis := 1n, max_restarts := 0n, tolerance := 1e-10r }
! =>
    ! print (solver 1n)
"#;

    #[test]
    fn spectral_site_verifies_callback_origin_and_completion() {
        let syntax = parser::parse(SOURCE).unwrap();
        let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let (index, proof) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, callee)| match callee.callee {
                Callee::Spectral(proof) => Some((index, proof)),
                _ => None,
            })
            .expect("owned matrix-free call");
        let owner = image
            .functions
            .iter()
            .enumerate()
            .find_map(|(n, entry)| {
                entry
                    .origin
                    .definition(ir.program())
                    .filter(|definition| definition.body == proof.origin)
                    .map(|_| FunctionId(n as u32))
            })
            .expect("matrix-free owner");
        for forged in [
            SpectralSite {
                origin: ExprId(usize::MAX),
                ..proof
            },
            SpectralSite {
                callback: owner,
                ..proof
            },
        ] {
            let mut bad = lower::islands(ir).unwrap();
            bad.sites[index].callee = Callee::Spectral(forged);
            assert!(verify::module(ir, &bad).is_err(), "{forged:?}");
        }
        let mut bad = image;
        let (pc, dest) = bad
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, located)| match located.op {
                Instruction::Call { site, dest, .. } if site.0 as usize == index => {
                    Some((pc, dest))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(bad.code[pc + 1].op, Instruction::Finish(dest));
        bad.code[pc + 1].op = Instruction::Finish(Reg(u16::MAX));
        assert!(verify::module(ir, &bad).is_err());
    }
}
