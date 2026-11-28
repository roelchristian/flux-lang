//! Operation-specific descriptions not encoded by the static signatures.
use super::{Builtin, CoreOp};

impl Builtin {
    pub(crate) fn documentation_notes(self) -> Option<(&'static str, Option<&'static str>)> {
        use CoreOp::*;
        Some(match self.op? {
            Add | Sub | Mul | Div => (
                "Compatible exact operands join without implicit conversion to r. Two real operands or two explicit cx operands are also supported. Ordinary division by zero is a fatal diagnostic.",
                None,
            ),
            Map => (
                "A unary callback ~a->~b maps a sequence [~a] to [~b]. Mapping table rows yields a sequence; mapping dictionary values retains the keys. Dense mapping preserves dimensions. Mapping an optional or result preserves its outer constructor, skipping absence and failure. Actions returned by the callback remain suspended.",
                Some(r#"@: (\x -> * x x) [1 2 3];"#),
            ),
            ResultSuccess => (
                "Wrap a value in a successful result without changing its type or executing it. Context supplies the error type.",
                Some("out:z^s := ^1 42z;"),
            ),
            ResultFailure => (
                "Construct a failed result from an error payload without transferring control. Context supplies the success type; use ^? for explicit propagation.",
                Some(r#"out:z^s := ^0 "not found";"#),
            ),
            ResOk => (
                "Test whether a result succeeded without extracting its payload or transferring control. ^+ is its unqualified alias.",
                None,
            ),
            ResBind => (
                "Apply a result-valued callable to a successful payload, leaving a prior failure unchanged. The callable must return a result with the same error type.",
                None,
            ),
            ArrayMap => (
                "Map a unary callable over the cells of a dense array. The result keeps the dimensions and uses the callback's result as its element type.",
                None,
            ),
            LinSolve => (
                "Solve A x = B. A must be square and B must be a vector or a matrix of right-hand-side columns, with the same leading dimension as A. The output keeps B's rank. Exact input returns rationals; real input returns binary64. Shape errors, singularity and nonfinite real results are linerr values. Host resource failures remain fatal.",
                Some(r#"lin.solve (form [2 2] [2z 1z 1z 2z]) (form [2] [1z 0z]);"#),
            ),
            MathSin => (
                "Sine of a finite binary64 angle in radians. Exact operands require explicit :r conversion; ordinary literals can acquire r from context.",
                Some("math.sin 0r;"),
            ),
            ArrayForm => (
                "The shape is a sequence of natural dimensions. Its volume must equal the source element count; a mismatch is fatal. The source is a sequence or dense array in logical row order.",
                Some("form [2 2] [1 2 3 4];"),
            ),
            ArrayReshape => (
                "Construct a dense array from a shape and a sequence. Shape dimensions are natural numbers, and their volume must match the input sequence length.",
                None,
            ),
            ArrayShape => (
                "Return the dimensions of a dense array as [n], including [] for rank zero.",
                Some("dim (form [2 2] [1 2 3 4]);"),
            ),
            CheckedDiv => (
                "Check scalar division and return a result with the numerr error type. Unlike /, a zero divisor is a recoverable error here.",
                Some("math.div 1q 0q;"),
            ),
            Reduce => (
                "Reduce left-to-right with a binary callback ~a->~a->~a, seeding from the first value. An empty lane yields absence. A dense reduction yields optional elements, without executing returned actions.",
                Some("@/ &+ [1 2 3];"),
            ),
            ArrayReduce => (
                "Reduce along the specified one-based axis using a binary callback ~a->~a->~a, seeding each lane from its first value. Empty lanes yield absence; the result is a dense array of optional elements.",
                None,
            ),
            IoPrint => (
                "Construct an action returning ()^ioerr when executed. Constructing the action does not print; use ! inside an effect context.",
                Some(r#"!^{ ! print "hello"; };"#),
            ),
            CsvRead => (
                "Construct a suspended read action. In a checked table context, use its closed named schema to validate the header and convert cells. Without that context, produce a raw string grid. Both return csverr failures.",
                None,
            ),
            CsvWrite => (
                "Construct a suspended write action for a supported named table schema. Retain schema field order and report an existing destination without overwriting it.",
                None,
            ),
            TableSelect => (
                "Return a table of the closed record or tuple rows produced by the callback. Renaming fields in the callback creates new checked labels, including when the table is empty.",
                None,
            ),
            InnerJoin | LeftJoin | SemiJoin | AntiJoin => (
                "A key function on each side must return the same hashable type. Join output keeps left order and, for pairs, matching right order. Absent optional keys match other absent keys.",
                None,
            ),
            _ => return None,
        })
    }
}
