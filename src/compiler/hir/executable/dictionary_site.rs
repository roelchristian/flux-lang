//! Verify the two projection signatures and source of a dictionary comprehension.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DictionarySite {
    pub(crate) origin: ExprId,
}

impl DictionarySite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let [key, value, entries] = call.operands() else {
            return None;
        };
        let (
            Type::Fun(key_input, key_output),
            Type::Fun(value_input, value_output),
            Type::Seq(item),
            Type::Dict(dict_key, dict_value),
        ) = (
            &source.node(*key).ty,
            &source.node(*value).ty,
            &source.node(*entries).ty,
            call.result(),
        )
        else {
            return None;
        };
        (call.operation() == CoreOp::ComprehensionDictionary
            && call.lift().is_none()
            && call.schema().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir)
            && equivalent_type(key_input, item)
            && equivalent_type(value_input, item)
            && equivalent_type(key_output, dict_key)
            && equivalent_type(value_output, dict_value))
        .then_some(Self { origin })
    }
}
