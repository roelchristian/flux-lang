use crate::{
    parser::Program,
    semantic::{prepare, Mode},
    Error,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Inspection {
    pub type_name: String,
    pub schema: Option<String>,
}

pub fn check(program: &Program) -> Result<(), Error> {
    prepare(program, Mode::Script).map(|_| ())
}

pub fn inspect_entry(program: &Program) -> Result<Inspection, Error> {
    prepare(program, Mode::Inspection)?
        .inspection()
        .cloned()
        .ok_or_else(|| Error::new(0, "no expression to inspect"))
}
