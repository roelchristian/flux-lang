//! Linear algebra's canonical operation names, arities and checked signatures.
use super::{Builtin, CoreOp};
use crate::types::{NominalId, Prim, Row, Type};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AlgebraInput {
    Natural,
    Real,
    Complex,
    DenseNumber,
    DenseReal,
    RealOperator,
    EigshOptions,
    DenseComplex,
}

impl AlgebraInput {
    pub(crate) fn instantiate(self, numeric: &Type) -> Type {
        match self {
            Self::Natural => Type::Prim(Prim::N),
            Self::Real => Type::Prim(Prim::R),
            Self::Complex => Type::Prim(Prim::Cx),
            Self::DenseNumber => Type::dense_array(numeric.clone()),
            Self::DenseReal => real_array(),
            Self::RealOperator => Type::Fun(Box::new(real_array()), Box::new(real_array())),
            Self::EigshOptions => record([
                ("basis", Type::Prim(Prim::N)),
                ("max_restarts", Type::Prim(Prim::N)),
                ("tolerance", Type::Prim(Prim::R)),
            ]),
            Self::DenseComplex => Type::dense_array(Type::Prim(Prim::Cx)),
        }
    }

    pub(crate) fn admits(self, numeric: &Type, actual: &Type) -> bool {
        let expected = self.instantiate(numeric);
        match (&expected, actual) {
            (Type::Record(expected), Type::Record(actual)) if self == Self::EigshOptions => {
                same_fields(expected, actual)
            }
            _ => expected == *actual,
        }
    }
}

fn real_array() -> Type {
    Type::dense_array(Type::Prim(Prim::R))
}

fn record(fields: impl IntoIterator<Item = (&'static str, Type)>) -> Type {
    Type::Record(Row {
        fields: fields
            .into_iter()
            .map(|(name, ty)| (name.to_owned(), ty))
            .collect(),
        tail: None,
    })
}

fn same_fields(expected: &Row, actual: &Row) -> bool {
    expected.tail == actual.tail
        && expected.fields.len() == actual.fields.len()
        && expected
            .fields
            .iter()
            .all(|field| actual.fields.contains(field))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AlgebraOutput {
    Eye,
    Same,
    SameArray,
    Real,
    Rank,
    Determinant,
    QuotientArray,
    RealArray,
    Eigh,
    RitzPairs,
    Lu,
    Qr,
    Solver,
    Complex,
    ComplexComponent,
    ComplexInner,
    ComplexMatrix,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AlgebraSignature {
    pub(crate) inputs: &'static [AlgebraInput],
    output: AlgebraOutput,
}

impl AlgebraSignature {
    pub(crate) fn fallible(self) -> bool {
        !matches!(self.output, AlgebraOutput::Eye) && !self.complex()
    }

    pub(crate) fn complex(self) -> bool {
        matches!(
            self.output,
            AlgebraOutput::Complex | AlgebraOutput::ComplexComponent
        )
    }

    pub(crate) fn domain_dependent(self) -> bool {
        matches!(
            self.output,
            AlgebraOutput::Determinant | AlgebraOutput::QuotientArray
        )
    }

    pub(crate) fn contextual_numeric(self, target: &Type) -> Option<&Type> {
        let Type::Result(value, _) = target else {
            return None;
        };
        match self.output {
            AlgebraOutput::Same => Some(value.as_ref()),
            AlgebraOutput::SameArray => value.array_element(),
            _ => None,
        }
    }

    /// Runtime factor records keep canonical field order. Equivalent
    /// checked record annotations may present the same fields differently.
    pub(crate) fn admits_output(self, numeric: &Type, actual: &Type) -> bool {
        let Some(expected) = self.output(numeric) else {
            return false;
        };
        match (&expected, actual) {
            (Type::Result(value, error), Type::Result(actual, other)) if error == other => {
                match (value.as_ref(), actual.as_ref()) {
                    (Type::Record(expected), Type::Record(actual)) => same_fields(expected, actual),
                    _ => value == actual,
                }
            }
            _ => expected == *actual,
        }
    }

    pub(crate) fn output(self, numeric: &Type) -> Option<Type> {
        use AlgebraOutput::*;
        let p = Type::Prim;
        let array = Type::dense_array;
        let failure = || {
            Type::Nominal(NominalId {
                name: "linerr".to_owned(),
                id: crate::standard_errors::owner_id("linerr").expect("standard linear error"),
            })
        };
        let value = match self.output {
            Eye => return Some(array(p(Prim::Z))),
            Complex => return Some(p(Prim::Cx)),
            ComplexComponent => return Some(p(Prim::R)),
            ComplexInner => p(Prim::Cx),
            ComplexMatrix => array(p(Prim::Cx)),
            Same => numeric.clone(),
            SameArray => array(numeric.clone()),
            Real => p(Prim::R),
            Rank => p(Prim::N),
            Determinant => p(match numeric {
                Type::Prim(Prim::N | Prim::Z) => Prim::Z,
                Type::Prim(Prim::Q | Prim::D) => Prim::Q,
                Type::Prim(Prim::R) => Prim::R,
                _ => return None,
            }),
            QuotientArray => array(p(match numeric {
                Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D) => Prim::Q,
                Type::Prim(Prim::R) => Prim::R,
                _ => return None,
            })),
            RealArray => real_array(),
            Eigh => record([("values", real_array()), ("vectors", real_array())]),
            RitzPairs => record([
                ("values", real_array()),
                ("vectors", real_array()),
                ("residuals", real_array()),
                ("iterations", p(Prim::N)),
            ]),
            Lu => record([
                ("p", Type::Seq(Box::new(p(Prim::N)))),
                ("l", real_array()),
                ("u", real_array()),
            ]),
            Qr => record([("q", real_array()), ("r", real_array())]),
            Solver => Type::Fun(
                Box::new(real_array()),
                Box::new(Type::Result(Box::new(real_array()), Box::new(failure()))),
            ),
        };
        Some(Type::Result(Box::new(value), Box::new(failure())))
    }
}

macro_rules! with_algebra_catalog {
    ($emit:ident($($prefix:tt)*)) => {
        $emit! {
            $($prefix)*;
            LinEye, "lin.eye", Collection, [Natural] -> Eye;
            LinDiag, "lin.diag", Collection, [DenseNumber] -> SameArray;
            LinTrace, "lin.trace", Reduction, [DenseNumber] -> Same;
            LinNorm, "lin.norm", Reduction, [DenseReal] -> Real;
            LinFrob, "lin.frob", Reduction, [DenseReal] -> Real;
            LinDet, "lin.det", Reduction, [DenseNumber] -> Determinant;
            LinRank, "lin.rank", Reduction, [DenseNumber] -> Rank;
            LinSolve, "lin.solve", Collection, [DenseNumber, DenseNumber] -> QuotientArray;
            LinInv, "lin.inv", Collection, [DenseNumber] -> QuotientArray;
            LinPow, "lin.pow", Collection, [DenseNumber, Natural] -> SameArray;
            LinLu, "lin.lu", Collection, [DenseReal] -> Lu;
            LinQr, "lin.qr", Collection, [DenseReal] -> Qr;
            LinCholesky, "lin.cholesky", Collection, [DenseReal] -> RealArray;
            LinLstsq, "lin.lstsq", Collection, [Real, DenseReal, DenseReal] -> RealArray;
            LinEigvalsh, "lin.eigvalsh", Collection, [DenseReal] -> RealArray;
            LinEigh, "lin.eigh", Collection, [DenseReal] -> Eigh;
            LinEigvalshRange, "lin.eigvalsh_range", Collection, [Natural, Natural, DenseReal] -> RealArray;
            LinEighRange, "lin.eigh_range", Collection, [Natural, Natural, DenseReal] -> Eigh;
            LinEigshApply, "lin.eigsh_apply", Collection, [Natural, Natural, RealOperator, EigshOptions] -> RitzPairs;
            LinLuSolver, "lin.lu_solver", Collection, [DenseReal] -> Solver;
            LinQrSolver, "lin.qr_solver", Collection, [Real, DenseReal] -> Solver;
            LinCholeskySolver, "lin.cholesky_solver", Collection, [DenseReal] -> Solver;
            CxMake, "cx.make", Scalar, [Real, Real] -> Complex;
            CxRe, "cx.re", Scalar, [Complex] -> ComplexComponent;
            CxIm, "cx.im", Scalar, [Complex] -> ComplexComponent;
            CxConj, "cx.conj", Scalar, [Complex] -> Complex;
            CxAbs, "cx.abs", Scalar, [Complex] -> ComplexComponent;
            CxArg, "cx.arg", Scalar, [Complex] -> ComplexComponent;
            CxSqrt, "cx.sqrt", Scalar, [Complex] -> Complex;
            CxRoot, "cx.root", Scalar, [Natural, Complex] -> Complex;
            CxPolar, "cx.polar", Scalar, [Real, Real] -> Complex;
            CxExp, "cx.exp", Scalar, [Complex] -> Complex;
            CxLn, "cx.ln", Scalar, [Complex] -> Complex;
            CxDot, "cx.dot", Reduction, [DenseComplex, DenseComplex] -> ComplexInner;
            CxMatMul, "cx.mul", Collection, [DenseComplex, DenseComplex] -> ComplexMatrix;
            CxAdjoint, "cx.adjoint", Collection, [DenseComplex] -> ComplexMatrix;
        }
    };
}

macro_rules! algebra_metadata {
    ($actual:expr;
     $($op:ident, $name:literal, $shape:expr, [$($input:ident),*] -> $output:ident;)*) => {
        match $actual {
            $(CoreOp::$op => Some(AlgebraSignature {
                inputs: &[$(AlgebraInput::$input),*],
                output: AlgebraOutput::$output,
            }),)*
            _ => None,
        }
    }
}

impl CoreOp {
    fn algebra_signature(self) -> Option<AlgebraSignature> {
        with_algebra_catalog!(algebra_metadata(self))
    }

    pub(crate) const fn dense_spectrum(self) -> bool {
        matches!(
            self,
            Self::LinEigvalsh | Self::LinEigh | Self::LinEigvalshRange | Self::LinEighRange
        )
    }

    pub(crate) fn is_linear_algebra(self) -> bool {
        self.algebra_signature().is_some_and(|sig| !sig.complex())
    }
}

impl Builtin {
    /// Algebra kernels with no authored operator input execute synchronously.
    pub(crate) fn callback_free_algebra(&self) -> bool {
        self.algebra_signature()
            .is_some_and(|signature| !signature.inputs.contains(&AlgebraInput::RealOperator))
    }

    pub(crate) fn algebra_signature(&self) -> Option<AlgebraSignature> {
        self.op?.algebra_signature()
    }
}
