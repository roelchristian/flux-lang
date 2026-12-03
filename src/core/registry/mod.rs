//! Shared identities, visibility, arity and behavior classification for Flux primitives.
//! Availability describes implemented runtime signatures, not just recognized spellings.
use crate::core::{lifting::LiftMode, operation::CoreOp};
use std::sync::LazyLock;

#[macro_use]
mod algebra;
mod exports;
mod help;
mod syntax;
mod tacit;
// The macro expands into both registry entries and checked mathematical signatures.
#[macro_use]
mod math;
pub(crate) use crate::core::numeric_domain::BinaryDomain;
pub use crate::core::numeric_domain::{promote, Numeric};
pub use crate::core::semantics::{CallbackBehavior, ExecutionContract, FailureBehavior};
use crate::types::Type;
pub(crate) use algebra::AlgebraInput;
pub use exports::module_items;
pub(crate) use math::{MathFamily, MathShape, MathType, MOMENTA_FIELDS};
pub(crate) use syntax::WINDOW_MAP;
pub(crate) use syntax::{
    combinator, historical_function_spellings, historical_modifier_at,
    historical_modifier_replacement, signa_modifier_at, structural_syntax, Combinator,
};
pub use syntax::{syntax_form, syntax_status, SyntaxForm, SyntaxStatus, FUNCTION_SYNTAX};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Availability {
    Runtime,
    Recognized,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Pure,
    ConstructAction,
    ExecuteAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rule {
    Arithmetic,
    Division,
    IntegralArithmetic,
    Power,
    Negation,
    SquareRoot,
    Order,
    Equality,
    StructuralEquality,
    ApproxEquality,
    Boolean,
    Cardinality,
    Range,
    Apply,
    Map,
    Filter,
    Group,
    Sort,
    Concat,
    Household,
    Lookup,
    Fold,
    Reduction,
    Statistics,
    Optional,
    Result,
    Table,
    Effect,
    Conversion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shape {
    Scalar,
    Elementwise,
    Reduction,
    Collection,
    Dependent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Equality {
    NotRequired,
    Elementwise,
    Structural,
    Tolerance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Builtin {
    pub canonical: &'static str,
    pub op: Option<CoreOp>,
    pub aliases: &'static [&'static str],
    pub arity: usize,
    pub effect: Effect,
    pub rule: Rule,
    pub shape: Shape,
    pub equality: Equality,
    pub availability: Availability,
    pub prelude: bool,
}

impl Builtin {
    pub(crate) fn math_operands<'a>(
        &self,
        inputs: &[&'a Type],
    ) -> Result<(MathShape, Vec<&'a Type>), &'static str> {
        if self.polynomial() {
            return self.polynomial_operands(inputs);
        }
        if self.distribution_grid() {
            let [distribution, points] = inputs else {
                return Err("distribution evaluation requires a distribution and observation");
            };
            let shape = MathShape::of(points);
            let point = shape
                .inner(points)
                .ok_or("invalid distribution observation grid")?;
            if MathShape::of(point) != MathShape::Scalar {
                return Err("distribution observation grids must have scalar elements");
            }
            return Ok((shape, vec![*distribution, point]));
        }
        if self.shape != Shape::Elementwise {
            return Ok((MathShape::Scalar, inputs.to_vec()));
        }
        let shape = match LiftMode::for_operands(inputs[0], inputs.get(1).copied())? {
            LiftMode::Scalar => MathShape::Scalar,
            LiftMode::LeftSequence | LiftMode::RightSequence | LiftMode::Pairwise => {
                MathShape::Sequence
            }
            LiftMode::LeftArray | LiftMode::RightArray | LiftMode::ArrayPair => MathShape::Dense,
        };
        let elems = inputs
            .iter()
            .map(|&ty| MathShape::of(ty).inner(ty).unwrap())
            .collect::<Vec<_>>();
        if elems
            .iter()
            .any(|ty| MathShape::of(ty) != MathShape::Scalar)
        {
            return Err("mathematical lifting is limited to one collection level");
        }
        Ok((shape, elems))
    }
}

use Availability::{Recognized, Runtime};
use Effect::{ConstructAction, ExecuteAction, Pure};
use Equality::{NotRequired, Tolerance};
use Shape::{Collection, Dependent, Elementwise, Reduction, Scalar};

// Registry defaults keep the entries focused on what distinguishes each operation.
// Overrides are named so equalities, aliases, and unavailable forms stay visible.
macro_rules! builtin {
    ($prelude:literal, $op:expr, $name:expr, $arity:expr, $rule:ident, $shape:expr
        $(, $field:ident: $value:expr)* $(,)?) => {
        Builtin {
            $($field: $value,)*
            ..Builtin {
                canonical: $name,
                op: $op,
                aliases: &[],
                arity: $arity,
                effect: Pure,
                rule: Rule::$rule,
                shape: $shape,
                equality: NotRequired,
                availability: Runtime,
                prelude: $prelude,
            }
        }
    };
}
macro_rules! prelude {
    ($op:ident, $($spec:tt)*) => {
        builtin!(true, Some(CoreOp::$op), $($spec)*)
    };
}
macro_rules! internal {
    ($op:ident, $($spec:tt)*) => {
        builtin!(false, Some(CoreOp::$op), $($spec)*)
    };
}
macro_rules! action {
    ($op:ident, $name:literal, $arity:literal, $shape:expr $(, $field:ident: $value:expr)*) => {
        internal!($op, $name, $arity, Effect, $shape, effect: ConstructAction $(, $field: $value)*)
    };
}

macro_rules! algebra_registry {
    ($($previous:expr,)*;
     $($op:ident, $name:literal, $shape:expr, [$($input:ident),*] -> $output:ident;)*) => {
        &[
            $($previous,)*
            $({
                const INPUTS: &[AlgebraInput] = &[$(AlgebraInput::$input),*];
                internal!($op, $name, INPUTS.len(), Household, $shape)
            },)*
        ]
    };
}

// Preserve the public Rust Builtin struct while authoring runtime metadata and
// arity together. The catalog produces both registry entries and the signature
// lookup; adding an operation cannot silently omit either view.
macro_rules! math_registry {
    ($($previous:expr,)*;
     $($op:ident, $name:literal, $shape:expr, $family:ident,
        [$($input:ident),*] -> $output:ident;)*) => {
        with_algebra_catalog!(algebra_registry(
            $($previous,)*
            $({
                const INPUTS: &[MathType] = &[$(MathType::$input),*];
                internal!($op, $name, INPUTS.len(), Household, $shape)
            },)*
        ))
    };
}

const SHAPE_SYMBOL: &str = "#.";
const FORM_SYMBOL: &str = "#*";
const DOT_SYMBOL: &str = "*/.";
const MAT_MUL_SYMBOL: &str = "*/:";
const CONTRACT_SYMBOL: &str = "*/#";

/// Import-free spellings first recognized by the canonical Tensor II scanner.
/// Keep these attached to the existing operation entries; qualified names do
/// not become implicit prelude bindings.
pub(crate) const TENSOR_SYMBOLS: &[&str] = &[
    SHAPE_SYMBOL,
    FORM_SYMBOL,
    DOT_SYMBOL,
    MAT_MUL_SYMBOL,
    CONTRACT_SYMBOL,
];

/// Registry of exact names; selectors such as .field are generated forms, not entries.
pub static REGISTRY: &[Builtin] = with_math_catalog!(math_registry(
    internal!(RecMerge, "rec.merge", 2, Household, Dependent),
    internal!(RecDrop, "rec.drop", 2, Household, Dependent),
    internal!(RecPath, "rec.path", 1, Household, Dependent),
    internal!(RecThen, "rec.then", 2, Household, Dependent),
    internal!(RecGet, "rec.get", 2, Household, Dependent),
    internal!(RecSet, "rec.set", 3, Household, Dependent),
    internal!(RecOver, "rec.over", 3, Household, Dependent),
    internal!(RecPreview, "rec.preview", 2, Household, Dependent),
    internal!(RecOverSome, "rec.over_some", 3, Household, Dependent),
    internal!(ArrayReshape, "arr.reshape", 2, Household, Collection),
    internal!(ArrayShape, "arr.shape", 1, Household, Collection, aliases: &["dim", SHAPE_SYMBOL]),
    internal!(ArrayRavel, "arr.ravel", 1, Household, Collection),
    internal!(ArrayAt, "arr.at", 2, Household, Collection),
    internal!(ArrayGet, "arr.get", 2, Lookup, Collection),
    internal!(
        ArrayBindVector,
        crate::core::shape::BIND_VECTOR,
        2,
        Lookup,
        Collection
    ),
    internal!(ArrayMap, "arr.map", 2, Household, Collection),
    internal!(ArrayZip, "arr.zip", 3, Household, Collection),
    internal!(ArrayOuter, "arr.outer", 3, Household, Collection),
    internal!(ArrayRankMap, "arr.rankmap", 3, Household, Collection, aliases: &["arr.rank"]),
    internal!(ArrayRankPair, "arr.rank2", 4, Household, Collection),
    internal!(ArrayStack, "arr.stack", 2, Household, Collection),
    internal!(ArrayReduceAxes, "arr.reds", 3, Fold, Reduction),
    internal!(ArrayFoldAxes, "arr.folds", 4, Fold, Reduction),
    internal!(ArrayContract, "arr.contract", 4, Arithmetic, Collection, aliases: &[CONTRACT_SYMBOL]),
    internal!(
        ArrayDerivedContract,
        "\0contractio.contract",
        6,
        Fold,
        Collection
    ),
    internal!(
        SequencePairMap,
        "\0contractio.pair-map",
        3,
        Household,
        Collection
    ),
    internal!(ArrayGather, "arr.gather", 3, Lookup, Collection),
    internal!(ArrayScatter, "arr.scatter", 4, Household, Collection),
    internal!(ArrayWindow, "arr.window", 3, Household, Collection),
    internal!(ArrayWindowMap, "arr.@[]", 4, Household, Collection),
    internal!(ArrayConvolve, "arr.conv", 3, Arithmetic, Collection),
    internal!(ArrayScan, "arr.scan", 3, Household, Collection),
    internal!(ArrayWindows, "arr.windows", 2, Household, Collection),
    internal!(ArraySelect, "arr.select", 2, Household, Collection),
    internal!(ArrayGrade, "arr.grade", 2, Household, Collection),
    internal!(ArrayPermute, "arr.permute", 2, Household, Collection),
    prelude!(ArrayForm, "form", 2, Household, Collection, aliases: &[FORM_SYMBOL]),
    internal!(ArrayAxes, "arr.axes", 2, Household, Collection),
    internal!(ArraySection, "arr.sect", 3, Household, Collection),
    internal!(ArraySumAxis, "arr.sum_axis", 2, Arithmetic, Reduction),
    internal!(
        ArraySumAxes,
        "\0derivatio.sum-axes",
        2,
        Arithmetic,
        Reduction
    ),
    internal!(ArrayReduce, "arr.red", 3, Fold, Reduction),
    internal!(ArrayFold, "arr.fold", 4, Fold, Reduction),
    internal!(ArrayScanAxis, "arr.scana", 4, Fold, Collection),
    internal!(ArrayDot, "arr.dot", 2, Arithmetic, Reduction, aliases: &[DOT_SYMBOL]),
    internal!(ArrayMatMul, "arr.mul", 2, Arithmetic, Collection, aliases: &[MAT_MUL_SYMBOL]),
    internal!(ArrayDiag, "arr.diag", 1, Household, Collection),
    prelude!(Add, "+", 2, Arithmetic, Elementwise),
    prelude!(Sub, "-", 2, Arithmetic, Elementwise),
    prelude!(Mul, "*", 2, Arithmetic, Elementwise),
    prelude!(Div, "/", 2, Division, Elementwise),
    internal!(CheckedDiv, "math.div", 2, Division, Scalar),
    internal!(Quantize, "math.quantize", 2, Conversion, Scalar),
    prelude!(Quotient, "//", 2, IntegralArithmetic, Elementwise),
    prelude!(Remainder, "%", 2, IntegralArithmetic, Elementwise),
    prelude!(Pow, "**", 2, Power, Elementwise),
    prelude!(Negate, "-:", 1, Negation, Elementwise),
    internal!(Sqrt, "math.sqrt", 1, SquareRoot, Elementwise),
    prelude!(Abs, "|", 1, Arithmetic, Elementwise),
    prelude!(Lt, "<", 2, Order, Elementwise),
    prelude!(Le, "<=", 2, Order, Elementwise),
    prelude!(Gt, ">", 2, Order, Elementwise),
    prelude!(Ge, ">=", 2, Order, Elementwise),
    prelude!(Equal, "=", 2, Equality, Elementwise, equality: Equality::Elementwise),
    prelude!(NotEqual, "/=", 2, Equality, Elementwise, equality: Equality::Elementwise),
    prelude!(EqualWhole, "==", 2, StructuralEquality, Scalar, equality: Equality::Structural),
    builtin!(
        true, None, "~=", 3, ApproxEquality, Dependent,
        equality: Tolerance, availability: Recognized
    ),
    prelude!(Not, "~", 1, Boolean, Elementwise),
    prelude!(And, "&&", 2, Boolean, Elementwise),
    prelude!(Or, "||", 2, Boolean, Elementwise),
    prelude!(Count, "#", 1, Cardinality, Reduction),
    prelude!(Range, "..", 2, Range, Collection),
    prelude!(Apply, "@", 2, Apply, Dependent),
    prelude!(ApplyTuple, "@@", 2, Apply, Dependent),
    prelude!(Map, "@:", 2, Map, Collection),
    prelude!(ContextPure, "@1", 1, Apply, Dependent),
    prelude!(ContextApply, "@::", 2, Apply, Dependent),
    prelude!(ContextBind, "@>>", 2, Apply, Dependent),
    prelude!(ContextTraverse, "@>/", 2, Apply, Dependent),
    prelude!(ContextCollect, "@//", 1, Apply, Dependent),
    prelude!(SequenceWindowMap, "@[]", 3, Household, Collection),
    prelude!(PrefixWindowMap, "@[", 2, Household, Collection),
    prelude!(SuffixWindowMap, "@]", 2, Household, Collection),
    prelude!(SequenceBlockMap, "@][", 3, Household, Collection),
    internal!(Iterate, "iter.repeat", 3, Apply, Dependent),
    prelude!(Filter, "?:", 2, Filter, Collection),
    prelude!(Group, "=:", 2, Group, Collection, equality: Equality::Structural),
    prelude!(GroupedReduce, "=:/", 3, Group, Collection, equality: Equality::Structural),
    prelude!(SortAsc, ">:", 2, Sort, Collection, aliases: &["df.sort"]),
    prelude!(SortDesc, "<:", 2, Sort, Collection),
    prelude!(Concat, "+:", 2, Concat, Collection, aliases: &["df.concat"]),
    prelude!(Zip, "*.", 2, Household, Collection),
    prelude!(Cartesian, "*:", 2, Household, Collection),
    prelude!(Distinct, "=.", 1, Household, Collection, equality: Equality::Structural),
    prelude!(Lookup, ".:", 2, Lookup, Dependent, equality: Equality::Structural),
    prelude!(Take, "[:", 2, Household, Collection, aliases: &["df.take"]),
    prelude!(Fold, "/:", 3, Fold, Reduction),
    prelude!(Reduce, "@/", 2, Fold, Reduction),
    prelude!(Scan, "\\:", 3, Fold, Collection),
    prelude!(Sum, "+/", 1, Reduction, Reduction),
    prelude!(Product, "*/", 1, Reduction, Reduction),
    prelude!(All, "&&/", 1, Reduction, Reduction),
    prelude!(Any, "||/", 1, Reduction, Reduction),
    prelude!(Max, ">/", 1, Reduction, Reduction),
    prelude!(Min, "</", 1, Reduction, Reduction),
    prelude!(
        Mean, "avg", 1, Statistics, Reduction,
        aliases: &["statistics.avg", "stats.avg", "stat.avg",
                   "statistics.mean", "stats.mean"]
    ),
    prelude!(
        Percentile, "pct", 2, Statistics, Reduction,
        aliases: &["statistics.pct", "stats.pct", "stat.pct"]
    ),
    prelude!(
        StdDev, "sd", 1, Statistics, Reduction,
        aliases: &["statistics.sd", "stats.sd"]
    ),
    builtin!(
        true, None, "cor", 2, Statistics, Reduction,
        aliases: &["statistics.cor", "stats.cor"],
        availability: Recognized
    ),
    prelude!(Drop, ":]", 2, Household, Collection, aliases: &["df.drop"]),
    prelude!(Slice, "sect", 3, Household, Collection),
    prelude!(Reverse, "rev", 1, Household, Collection),
    prelude!(Flatten, ",.", 1, Household, Collection),
    prelude!(Transpose, "|:", 1, Household, Collection),
    prelude!(Median, "med", 1, Statistics, Reduction),
    prelude!(Variance, "var", 1, Statistics, Reduction),
    prelude!(Absent, "?0", 0, Optional, Scalar),
    prelude!(Present, "?1", 1, Optional, Dependent),
    prelude!(Has, "?+", 1, Optional, Scalar),
    prelude!(Default, "??", 2, Optional, Dependent),
    prelude!(Unwrap, "?!", 1, Optional, Dependent),
    prelude!(ResultFailure, "^0", 1, Result, Dependent),
    prelude!(ResultSuccess, "^1", 1, Result, Dependent),
    prelude!(MaterializeSequence, ":[]", 1, Conversion, Collection),
    prelude!(TableFrom, "#:", 1, Table, Collection),
    prelude!(Rows, ":#", 1, Table, Collection),
    prelude!(InnerJoin, "*=", 4, Table, Collection, equality: Equality::Structural),
    prelude!(LeftJoin, "*?", 4, Table, Collection, equality: Equality::Structural),
    prelude!(ComposedWrap, "!<", 1, Conversion, Dependent),
    prelude!(ComposedUnwrap, "!>", 1, Conversion, Dependent),
    internal!(Execute, "!", 1, Effect, Dependent, effect: ExecuteAction),
    internal!(TableRows, "#[", 1, Table, Collection),
    internal!(
        ComprehensionDictionary,
        "\0comprehensio.dictionary",
        3,
        Household,
        Collection
    ),
    internal!(
        ComprehensionRows,
        "\0comprehensio.rows",
        1,
        Table,
        Collection
    ),
    internal!(
        ComprehensionEntries,
        "\0comprehensio.entries",
        1,
        Household,
        Collection
    ),
    internal!(
        SequenceZipProduct,
        "\0comprehensio.zip-product",
        1,
        Household,
        Collection
    ),
    internal!(
        SequenceCartesianProduct,
        "\0comprehensio.cartesian-product",
        1,
        Household,
        Collection
    ),
    internal!(InclusiveScan, "\0derivatio.scan", 2, Fold, Collection),
    internal!(
        ArrayInclusiveScanAxis,
        "\0derivatio.scan-axis",
        3,
        Fold,
        Collection
    ),
    internal!(ToNatural, ":n", 1, Conversion, Elementwise),
    internal!(ToInteger, ":z", 1, Conversion, Elementwise),
    internal!(ToRational, ":q", 1, Conversion, Elementwise),
    internal!(ToDecimal, ":d", 1, Conversion, Elementwise),
    internal!(ToReal, ":r", 1, Conversion, Elementwise),
    internal!(ToComplex, ":cx", 1, Conversion, Elementwise),
    action!(IoPrint, "io.print", 1, Dependent, aliases: &["io.println", "print"]),
    action!(IoRead, "io.read", 1, Dependent),
    action!(IoWrite, "io.write", 2, Dependent),
    action!(IoExists, "io.exists", 1, Dependent, aliases: &["fs.exists"]),
    action!(CsvRead, "csv.read", 1, Dependent, aliases: &["io.read_csv"]),
    action!(CsvWrite, "csv.write", 2, Dependent, aliases: &["io.write_csv"]),
    internal!(CsvDecode, "csv.decode", 1, Result, Dependent),
    internal!(CsvEncode, "csv.encode", 1, Result, Dependent),
    internal!(Aggregate, "df.agg", 3, Table, Collection),
    internal!(Extend, "df.extend", 2, Table, Collection),
    internal!(OptMap, "opt.map", 2, Optional, Dependent),
    internal!(OptBind, "opt.bind", 2, Optional, Dependent),
    internal!(OptResult, "opt.result", 2, Result, Dependent),
    internal!(OptOrElse, "opt.or_else", 2, Optional, Dependent),
    internal!(OptFilter, "opt.filter", 2, Optional, Dependent),
    internal!(OptFold, "opt.fold", 3, Optional, Dependent),
    internal!(OptJoin, "opt.join", 1, Optional, Dependent),
    internal!(OptZip, "opt.zip", 2, Optional, Dependent),
    internal!(OptGuard, "opt.guard", 1, Optional, Dependent),
    internal!(ResMap, "res.map", 2, Result, Dependent),
    internal!(ResMapErr, "res.maperr", 2, Result, Dependent),
    internal!(ResCollect, "res.collect", 1, Result, Collection),
    internal!(ResPartition, "res.partition", 1, Result, Collection),
    internal!(ResOk, "res.ok", 1, Result, Dependent, aliases: &["^+"]),
    internal!(ResBind, "res.bind", 2, Result, Dependent),
    internal!(ResOptional, "res.optional", 1, Result, Dependent),
    internal!(OptAp, "opt.ap", 2, Optional, Dependent),
    internal!(OptCollect, "opt.collect", 1, Optional, Collection),
    internal!(OptTraverse, "opt.traverse", 2, Optional, Collection),
    internal!(ResAp, "res.ap", 2, Result, Dependent),
    internal!(ResTraverse, "res.traverse", 2, Result, Collection),
    internal!(ResBimap, "res.bimap", 3, Result, Dependent),
    internal!(
        SequencePure,
        "\0monas.sequence-pure",
        1,
        Household,
        Collection
    ),
    internal!(SeqAp, "seq.ap", 2, Map, Collection),
    internal!(SeqBind, "seq.bind", 2, Map, Collection),
    internal!(SeqCollect, "seq.collect", 1, Map, Collection),
    internal!(SeqTraverse, "seq.traverse", 2, Map, Collection),
    internal!(ResJoin, "res.join", 1, Result, Dependent),
    internal!(SeqJoin, "seq.join", 1, Map, Collection),
    internal!(OptLift2, "opt.lift2", 3, Optional, Dependent),
    internal!(ResLift2, "res.lift2", 3, Result, Dependent),
    internal!(SeqLift2, "seq.lift2", 3, Map, Collection),
    action!(ActionPure, "act.pure", 1, Dependent),
    action!(ActResPure, "actres.pure", 1, Dependent),
    action!(ActResMap, "actres.map", 2, Dependent),
    action!(ActResApply, "actres.ap", 2, Dependent),
    action!(ActResBind, "actres.bind", 2, Dependent),
    action!(ActResTraverse, "actres.traverse", 2, Collection),
    action!(ActResCollect, "actres.collect", 1, Collection),
    internal!(ActResWrap, "actres.wrap", 1, Conversion, Dependent),
    internal!(ActResUnwrap, "actres.unwrap", 1, Conversion, Dependent),
    action!(ActResLift, "actres.lift", 1, Dependent),
    action!(ActResFromInner, "actres.from_result", 1, Dependent),
    action!(ActResRecover, "actres.recover", 2, Dependent),
    action!(ActOptPure, "actopt.pure", 1, Dependent),
    action!(ActOptMap, "actopt.map", 2, Dependent),
    action!(ActOptApply, "actopt.ap", 2, Dependent),
    action!(ActOptBind, "actopt.bind", 2, Dependent),
    action!(ActOptTraverse, "actopt.traverse", 2, Collection),
    action!(ActOptCollect, "actopt.collect", 1, Collection),
    internal!(ActOptWrap, "actopt.wrap", 1, Conversion, Dependent),
    internal!(ActOptUnwrap, "actopt.unwrap", 1, Conversion, Dependent),
    action!(ActOptLift, "actopt.lift", 1, Dependent),
    action!(ActOptFromInner, "actopt.from_optional", 1, Dependent),
    action!(ActOptRecover, "actopt.recover", 2, Dependent),
    action!(ActionMap, "act.map", 2, Dependent),
    action!(ActionAp, "act.ap", 2, Dependent),
    action!(ActionBind, "act.bind", 2, Dependent),
    action!(ActionJoin, "act.join", 1, Dependent),
    action!(ActionLift2, "act.lift2", 3, Dependent),
    action!(ActionCollect, "act.collect", 1, Collection),
    action!(ActionTraverse, "act.traverse", 2, Collection),
    action!(ActionMapResult, "act.map_result", 2, Dependent),
    action!(ActionBindResult, "act.bind_result", 2, Dependent),
    action!(ActionTraverseResult, "act.traverse_result", 2, Collection),
    action!(ActionApResult, "act.ap_result", 2, Dependent),
    action!(ActionCollectResult, "act.collect_result", 1, Collection),
    action!(ActionMapOptional, "act.map_optional", 2, Dependent),
    action!(ActionBindOptional, "act.bind_optional", 2, Dependent),
    action!(ActionApOptional, "act.ap_optional", 2, Dependent),
    action!(
        ActionTraverseOptional,
        "act.traverse_optional",
        2,
        Collection
    ),
    action!(ActionCollectOptional, "act.collect_optional", 1, Collection),
    action!(ReadLine, "io.readln", 0, Scalar),
    action!(FsList, "fs.ls", 1, Scalar),
    action!(FsMkdir, "fs.mkdir", 1, Scalar),
    internal!(FsBase, "fs.base", 1, Household, Scalar),
    internal!(FsJoin, "fs.join", 2, Household, Scalar),
    action!(SysArgs, "sys.args", 0, Scalar),
    action!(SysEnv, "sys.env", 1, Scalar),
    action!(SysPid, "sys.pid", 0, Scalar),
    action!(ClockNow, "clock.now", 0, Scalar),
    action!(ClockMonotonic, "clock.monotonic", 0, Scalar),
    internal!(StrUpper, "str.upper", 1, Household, Scalar),
    internal!(StrLower, "str.lower", 1, Household, Scalar),
    internal!(StrTrim, "str.trim", 1, Household, Scalar),
    internal!(StrSplit, "str.split", 2, Household, Collection),
    internal!(StrJoin, "str.join", 2, Household, Collection),
    internal!(RenderScalar, "\0textus.scalar", 1, Household, Scalar),
    internal!(RenderFormat, "\0textus.format", 2, Household, Scalar),
    internal!(StrGraphemes, "str.graphemes", 1, Household, Collection),
    internal!(StrGraphemeCount, "str.grapheme_count", 1, Household, Scalar),
    internal!(StrNfc, "str.nfc", 1, Household, Scalar),
    internal!(StrNfd, "str.nfd", 1, Household, Scalar),
    internal!(StrNfkc, "str.nfkc", 1, Household, Scalar),
    internal!(StrNfkd, "str.nfkd", 1, Household, Scalar),
    internal!(RxFind, "rx.find", 2, Result, Scalar),
    internal!(DtDays, "dt.days", 1, Result, Scalar),
    internal!(DtDate, "dt.date", 1, Result, Scalar),
    internal!(JsonEncode, "json.encode", 1, Result, Dependent),
    internal!(JsonDecode, "json.decode", 1, Result, Dependent),
    internal!(SemiJoin, "df.semi", 4, Table, Collection),
    internal!(AntiJoin, "df.anti", 4, Table, Collection),
    internal!(RightJoin, "df.right", 4, Table, Collection),
    internal!(FullJoin, "df.full", 4, Table, Collection),
    internal!(CrossJoin, "df.cross", 2, Table, Collection),
    internal!(AsofJoin, "df.asof", 6, Table, Collection),
    internal!(QueryFrom, "query.from", 1, Table, Collection),
    internal!(QuerySelect, "query.select", 2, Table, Collection),
    internal!(QueryFilter, "query.filter", 2, Table, Collection),
    internal!(QuerySort, "query.sort", 3, Table, Collection),
    internal!(QueryLimit, "query.limit", 2, Table, Collection),
    internal!(QueryDistinct, "query.distinct", 1, Table, Collection),
    internal!(QueryMaterialize, "query.run", 1, Table, Collection),
    internal!(QueryExplain, "query.explain", 1, Table, Scalar, aliases: &["df.explain"]),
    internal!(QueryJoin, "query.join", 4, Table, Collection),
    internal!(QueryLeft, "query.left", 4, Table, Collection),
    internal!(QuerySemi, "query.semi", 4, Table, Collection),
    internal!(QueryAnti, "query.anti", 4, Table, Collection),
    internal!(QueryAggregate, "query.aggregate", 3, Table, Collection),
    internal!(QueryProfile, "query.profile", 1, Table, Collection, aliases: &["df.profile"]),
    internal!(QueryWindow, "query.window", 2, Table, Collection),
    internal!(QueryReshape, "query.reshape", 2, Table, Collection),
    action!(ArrowRead, "arrow.read", 1, Dependent),
    action!(ArrowWrite, "arrow.write", 2, Scalar),
    action!(ArrowFold, "arrow.fold", 3, Dependent),
    action!(ArrowFoldUntil, "arrow.fold_until", 3, Dependent),
    action!(ParquetRead, "parquet.read", 1, Dependent),
    action!(ParquetWrite, "parquet.write", 2, Scalar),
    internal!(GroupCount, "df.countby", 2, Table, Collection),
    internal!(GroupDistinctCount, "df.ndistinctby", 3, Table, Collection),
    internal!(GroupSum, "df.sumby", 3, Table, Collection),
    internal!(GroupProduct, "df.prodby", 3, Table, Collection),
    internal!(GroupMean, "df.meanby", 3, Table, Collection),
    internal!(GroupMedian, "df.medianby", 3, Table, Collection),
    internal!(GroupQuantile, "df.quantileby", 4, Table, Collection),
    internal!(GroupVariance, "df.varby", 3, Table, Collection),
    internal!(GroupSd, "df.sdby", 3, Table, Collection),
    internal!(GroupMin, "df.minby", 3, Table, Collection),
    internal!(GroupMax, "df.maxby", 3, Table, Collection),
    internal!(GroupFirst, "df.firstby", 3, Table, Collection),
    internal!(GroupLast, "df.lastby", 3, Table, Collection),
    internal!(GroupAll, "df.allby", 3, Table, Collection),
    internal!(GroupAny, "df.anyby", 3, Table, Collection),
    internal!(GroupCov, "df.covby", 4, Table, Collection),
    internal!(GroupCor, "df.corby", 4, Table, Collection),
    internal!(WindowRownum, "df.rownum", 3, Table, Collection),
    internal!(WindowRank, "df.rank", 3, Table, Collection),
    internal!(WindowDenseRank, "df.denserank", 3, Table, Collection),
    internal!(WindowLag, "df.lag", 5, Table, Collection),
    internal!(WindowLead, "df.lead", 5, Table, Collection),
    internal!(WindowCumsum, "df.cumsum", 4, Table, Collection),
    internal!(WindowRollMean, "df.rollmean", 5, Table, Collection),
    internal!(TableExplode, "df.explode", 2, Table, Collection),
    internal!(TableUnpivot, "df.unpivot", 2, Table, Collection),
    internal!(TablePivot, "df.pivot", 4, Table, Collection),
    internal!(TableSchemaInfo, "df.schema", 1, Table, Collection),
    internal!(TableDescribeInfo, "df.describe", 1, Table, Collection),
    internal!(TableUnion, "df.union", 2, Table, Collection),
    internal!(DistinctBy, "df.distinctby", 2, Group, Collection, equality: Equality::Structural),
    internal!(TableDistinct, "df.distinct", 1, Table, Collection),
    internal!(StructuralRows, "df.structural", 1, Table, Collection),
    internal!(TableSelect, "df.select", 2, Table, Collection),
    internal!(DropNa, "df.dropna", 2, Table, Collection),
    internal!(Fill, "df.fill", 2, Table, Collection),
    internal!(PresentOnly, "df.present", 1, Table, Collection),
    internal!(StreamUnfold, "stream.unfold", 2, Apply, Dependent),
    internal!(StreamIterate, "stream.iterate", 2, Apply, Dependent),
    internal!(StreamRepeat, "stream.repeat", 1, Conversion, Dependent),
    internal!(StreamFrom, "stream.from", 1, Conversion, Dependent),
    internal!(StreamRange, "stream.range", 2, Range, Dependent),
    internal!(StreamMap, "stream.map", 2, Map, Dependent),
    internal!(StreamFilter, "stream.filter", 2, Filter, Dependent),
    internal!(StreamTake, "stream.take", 2, Lookup, Dependent),
    internal!(StreamDrop, "stream.drop", 2, Lookup, Dependent),
    internal!(StreamTakeWhile, "stream.takewhile", 2, Filter, Dependent),
    internal!(StreamScan, "stream.scan", 3, Fold, Dependent),
    internal!(StreamZip, "stream.zip", 2, Conversion, Dependent),
    internal!(StreamConcat, "stream.concat", 2, Concat, Dependent),
    internal!(StreamInterleave, "stream.interleave", 2, Concat, Dependent),
    internal!(StreamBatch, "stream.batch", 2, Conversion, Dependent),
    internal!(StreamWindow, "stream.window", 2, Conversion, Dependent),
    internal!(StreamFold, "stream.fold", 3, Fold, Dependent),
    internal!(StreamFoldWith, "stream.foldwith", 3, Fold, Dependent),
    internal!(StreamCollect, "stream.collect", 1, Conversion, Dependent),
));

// Typed lowering targets only; no new source or module-export spellings.
static COLLECTION_KERNELS: &[Builtin] = &[
    internal!(
        ArrayCartesianMany,
        crate::core::applicatio::CARTESIAN_MAP,
        2,
        Map,
        Collection
    ),
    internal!(
        ArrayRankMany,
        crate::core::applicatio::RANK_MAP,
        3,
        Household,
        Collection
    ),
    internal!(
        AlignedMap,
        crate::core::applicatio::ALIGNED_MAP,
        2,
        Map,
        Collection
    ),
    internal!(
        StreamFlatMap,
        "\0comprehensio.stream-flatmap",
        2,
        Household,
        Dependent
    ),
    internal!(
        StreamWindowMap,
        "<stream window map>",
        3,
        Household,
        Dependent
    ),
    internal!(
        StreamBatchMap,
        "<stream batch map>",
        3,
        Household,
        Dependent
    ),
    internal!(QuerySortAsc, "<query ascending sort>", 2, Table, Collection),
    internal!(
        QuerySortDesc,
        "<query descending sort>",
        2,
        Table,
        Collection
    ),
];

// Indexed by the operation discriminant; aliases share the same execution contract.
static OPERATIONS: LazyLock<Vec<Option<&'static Builtin>>> = LazyLock::new(|| {
    let len = REGISTRY
        .iter()
        .chain(COLLECTION_KERNELS)
        .filter_map(|meta| meta.op)
        .map(|op| op as usize + 1)
        .max()
        .unwrap_or(0);
    let mut operations: Vec<Option<&'static Builtin>> = vec![None; len];
    for meta in REGISTRY.iter().chain(COLLECTION_KERNELS) {
        if let Some(op) = meta.op {
            let slot = &mut operations[op as usize];
            if let Some(other) = slot {
                assert_eq!(meta.arity, other.arity, "arity differs for builtin alias");
                assert_eq!(
                    meta.effect, other.effect,
                    "effect differs for builtin alias"
                );
            } else {
                *slot = Some(meta);
            }
        }
    }
    operations
});

pub fn for_operation(op: CoreOp) -> Option<&'static Builtin> {
    OPERATIONS.get(op as usize).copied().flatten()
}

impl CoreOp {
    pub(crate) fn lift_arity(self) -> Option<usize> {
        for_operation(self)
            .filter(|spec| spec.shape == Shape::Elementwise)
            .map(|spec| spec.arity)
    }
}

pub fn lookup(name: &str) -> Option<&'static Builtin> {
    REGISTRY
        .iter()
        .find(|b| b.canonical == name || b.aliases.contains(&name))
        .or_else(|| match name {
            crate::core::applicatio::CARTESIAN_MAP => for_operation(CoreOp::ArrayCartesianMany),
            crate::core::applicatio::RANK_MAP => for_operation(CoreOp::ArrayRankMany),
            crate::core::applicatio::ALIGNED_MAP => for_operation(CoreOp::AlignedMap),
            crate::core::comprehensio::STREAM_FLATMAP => for_operation(CoreOp::StreamFlatMap),
            crate::core::comprehensio::STREAM_LEAF => for_operation(CoreOp::StreamFrom),
            _ => None,
        })
}

/// Retired surface spellings are diagnostic metadata, not executable aliases.
const RETIRED_SPELLINGS: &[(&str, &str)] = &[
    ("^", "**"),
    ("^/", "math.sqrt"),
    ("&:", "*."),
    ("take", "[:"),
    ("drop", ":]"),
    ("slice", "sect"),
    ("flat", ",."),
    ("tr", "|:"),
];

pub(crate) fn concordia_replacement(name: &str) -> Option<&'static str> {
    RETIRED_SPELLINGS
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, replacement)| *replacement)
}

pub(crate) fn retired_spellings() -> impl Iterator<Item = &'static str> {
    RETIRED_SPELLINGS.iter().map(|(old, _)| *old)
}

pub fn canonical(name: &str) -> &str {
    lookup(name).map_or(name, |b| b.canonical)
}

// Exposed unqualified aliases. Other aliases require a native import or are for dispatch.
const PRELUDE_ALIASES: &[&str] = &["print", "dim", "^+"];

pub fn prelude_arity(name: &str) -> Option<usize> {
    lookup(name)
        .filter(|b| {
            (b.prelude && b.canonical == name)
                || PRELUDE_ALIASES.contains(&name)
                || TENSOR_SYMBOLS.contains(&name)
        })
        .map(|b| b.arity)
}

pub fn runtime_arity(name: &str) -> Option<usize> {
    if let Some(b) = lookup(name) {
        return (b.availability == Runtime).then_some(b.arity);
    }
    let bytes = name.as_bytes();
    if bytes.first() == Some(&b'.')
        && bytes.len() > 1
        && (bytes[1..].iter().all(u8::is_ascii_digit)
            || bytes[1].is_ascii_lowercase()
                && bytes[2..]
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_'))
    {
        return Some(1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    #[test]
    fn canonical_names_and_aliases_are_unique() {
        let mut names = HashSet::new();
        for b in REGISTRY {
            assert!(names.insert(b.canonical), "duplicate {}", b.canonical);
            for a in b.aliases {
                assert!(names.insert(*a), "duplicate {a}");
                assert_eq!(lookup(a), Some(b));
                assert!(
                    PRELUDE_ALIASES.contains(a)
                        || TENSOR_SYMBOLS.contains(a)
                        || prelude_arity(a).is_none(),
                    "alias should not leak into prelude"
                );
            }
        }
    }
    #[test]
    fn module_exports_have_registry_arity_and_legacy_unsupported_spellings() {
        for module in [
            "io",
            "csv",
            "df",
            "stats",
            "statistics",
            "math",
            "poly",
            "num",
            "stat",
            "dist",
            "rng",
            "reg",
            "infer",
            "rec",
            "query",
            "stream",
            "arrow",
            "parquet",
            "opt",
            "res",
            "fs",
            "sys",
            "str",
            "rx",
            "dt",
            "clock",
            "json",
            "arr",
        ] {
            let mut names = HashSet::new();
            for (name, arity) in module_items(module).unwrap() {
                assert!(names.insert(name));
                assert_eq!(lookup(&format!("{module}.{name}")).unwrap().arity, arity);
            }
        }
        assert_eq!(canonical("statistics.mean"), "avg");
        assert!(lookup("table.agg").is_none());
        assert!(module_items("table").is_none());
        assert_eq!(lookup("csv.write").unwrap().effect, ConstructAction);
        assert_eq!(lookup("!").unwrap().effect, ExecuteAction);
        assert_eq!(prelude_arity("*?"), Some(4));
        assert_eq!(runtime_arity("*?"), Some(4));
        assert_eq!(runtime_arity(".field"), Some(1));
        assert_eq!(runtime_arity("io.read"), Some(1));
        assert_eq!(runtime_arity(":d"), Some(1));
        assert_eq!(runtime_arity("math.quantize"), Some(2));
        assert_eq!(prelude_arity("print"), Some(1));
        assert_eq!(canonical("print"), "io.print");
        assert_eq!(runtime_arity(":q"), Some(1));
    }
    #[test]
    fn sequence_operators_keep_canonical_arities_and_historical_replacements() {
        for (alias, primary, arity) in [
            ("take", "[:", 2),
            ("drop", ":]", 2),
            ("slice", "sect", 3),
            ("flat", ",.", 1),
            ("tr", "|:", 1),
        ] {
            let spec = lookup(primary).unwrap();
            assert_eq!(concordia_replacement(alias), Some(primary));
            assert_eq!(canonical(alias), alias);
            assert!(lookup(alias).is_none());
            assert_eq!(for_operation(spec.op.unwrap()), Some(spec));
            assert!(prelude_arity(alias).is_none());
            assert_eq!(prelude_arity(primary), Some(arity));
        }
        assert_eq!(canonical("rev"), "rev");
        assert_eq!(prelude_arity("@/"), Some(2));
        assert_eq!(for_operation(CoreOp::Reduce), lookup("@/"));
        assert_eq!(prelude_arity("statistics.mean"), None);
    }

    #[test]
    fn tensor_symbols_reuse_registered_operations_without_exporting_qualified_names() {
        assert_eq!(TENSOR_SYMBOLS.len(), 5);
        for (symbol, name, op, arity) in [
            ("#.", "arr.shape", CoreOp::ArrayShape, 1),
            ("#*", "form", CoreOp::ArrayForm, 2),
            ("*/.", "arr.dot", CoreOp::ArrayDot, 2),
            ("*/:", "arr.mul", CoreOp::ArrayMatMul, 2),
            ("*/#", "arr.contract", CoreOp::ArrayContract, 4),
        ] {
            assert!(TENSOR_SYMBOLS.contains(&symbol));
            assert_eq!(lookup(symbol), for_operation(op));
            assert_eq!(lookup(symbol), lookup(name));
            assert_eq!(prelude_arity(symbol), Some(arity));
            assert_eq!(runtime_arity(symbol), Some(arity));
            if name.starts_with("arr.") {
                assert_eq!(prelude_arity(name), None);
            }
        }
        assert_ne!(lookup("#*"), lookup("arr.reshape"));
    }

    #[test]
    fn qualified_table_collection_names_reuse_existing_operations() {
        for (member, canonical_name, op) in [
            ("sort", ">:", CoreOp::SortAsc),
            ("concat", "+:", CoreOp::Concat),
            ("take", "[:", CoreOp::Take),
            ("drop", ":]", CoreOp::Drop),
        ] {
            let spec = for_operation(op).unwrap();
            assert_eq!(spec.canonical, canonical_name);
            let qualified = format!("df.{member}");
            assert!(module_items("df").unwrap().any(|item| item == (member, 2)));
            assert_eq!(lookup(&qualified), Some(spec));
            assert_eq!(prelude_arity(&qualified), None);
            assert!(lookup(&format!("table.{member}")).is_none());
        }
    }

    #[test]
    fn dense_operators_keep_named_aliases_and_native_visibility() {
        assert_eq!(lookup("dim"), lookup("arr.shape"));
        assert_eq!(prelude_arity("dim"), Some(1));
        assert_eq!(
            lookup("form").and_then(|entry| entry.op),
            Some(CoreOp::ArrayForm)
        );
        assert_eq!(prelude_arity("form"), Some(2));
        assert_ne!(lookup("form"), lookup("arr.reshape"));
        assert_eq!(lookup("arr.rank"), lookup("arr.rankmap"));
        for (member, arity) in [
            ("axes", 2),
            ("sect", 3),
            ("red", 3),
            ("fold", 4),
            ("scana", 4),
            ("dot", 2),
            ("mul", 2),
            ("diag", 1),
            ("rank", 3),
            ("rank2", 4),
            ("stack", 2),
            ("reds", 3),
            ("folds", 4),
            ("contract", 4),
            ("gather", 3),
            ("scatter", 4),
            ("window", 3),
            ("conv", 3),
        ] {
            let qualified = format!("arr.{member}");
            assert_eq!(prelude_arity(&qualified), None);
            assert_eq!(runtime_arity(&qualified), Some(arity));
            assert!(module_items("arr")
                .unwrap()
                .any(|item| item == (member, arity)));
        }
    }

    #[test]
    fn retired_spellings_are_diagnostic_metadata_only() {
        for (old, primary, op, arity) in [
            ("^", "**", CoreOp::Pow, 2),
            ("&:", "*.", CoreOp::Zip, 2),
            ("^/", "math.sqrt", CoreOp::Sqrt, 1),
        ] {
            assert_eq!(concordia_replacement(old), Some(primary));
            assert_eq!(canonical(old), old);
            assert_eq!(lookup(primary), for_operation(op));
            assert_eq!(runtime_arity(primary), Some(arity));
        }
        for &(old, replacement) in RETIRED_SPELLINGS {
            assert!(lookup(old).is_none(), "{old}");
            assert!(prelude_arity(old).is_none(), "{old}");
            assert!(runtime_arity(old).is_none(), "{old}");
            assert!(lookup(replacement).is_some(), "{replacement}");
        }
        assert_eq!(prelude_arity("math.sqrt"), None);
        assert_eq!(lookup("sqrt"), None);
        assert!(module_items("math")
            .unwrap()
            .any(|item| item == ("sqrt", 1)));
    }

    #[test]
    fn registered_numeric_rules_fix_result_domains() {
        use Numeric::*;
        let domain = |name| BinaryDomain::from_rule(lookup(name).unwrap().rule).unwrap();
        for op in ["+", "-", "*"] {
            for value in [N, Z, Q, D, R] {
                assert_eq!(domain(op).result(op, value), Ok(value));
            }
        }
        for op in ["//", "%", ".."] {
            assert_eq!(domain(op).result(op, N), Ok(N));
            assert_eq!(domain(op).result(op, Z), Ok(Z));
            for value in [Q, D, R] {
                assert!(domain(op).result(op, value).is_err());
            }
        }
        for value in [N, Z, Q, D] {
            assert_eq!(domain("/").result("/", value), Ok(Q));
        }
        assert_eq!(domain("/").result("/", R), Ok(R));
        assert_eq!(domain("**"), BinaryDomain::Power);
    }

    #[test]
    fn joins_are_symmetric_and_keep_approximate_separate() {
        use Numeric::*;
        for a in [N, Z, Q, D, R] {
            assert_eq!(promote(a, a), Some(a));
            for b in [N, Z, Q, D, R] {
                assert_eq!(promote(a, b), promote(b, a));
            }
        }
        assert_eq!(promote(N, Z), Some(Z));
        assert_eq!(promote(N, D), Some(D));
        assert_eq!(promote(D, Q), Some(Q));
        assert_eq!(promote(Q, R), None);
    }
}
