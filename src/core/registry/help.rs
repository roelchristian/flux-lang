//! Operation-specific descriptions not encoded by the static signatures.
use super::{Builtin, CoreOp};

impl Builtin {
    /// Preferred Statistica spelling, not a dispatch alias or a claim of
    /// identical algorithms, accepted domains, or failure behavior.
    pub(crate) fn statistica_successor(self) -> Option<&'static str> {
        use CoreOp::*;
        Some(match self.op {
            Some(Mean) => "stat.mean",
            Some(Median) => "stat.median",
            Some(Variance) => "stat.var",
            Some(StdDev) => "stat.sd",
            Some(Percentile) => "stat.percentile",
            None if self.canonical == "cor" => "stat.cor",
            _ => return None,
        })
    }

    pub(crate) fn documentation_notes(self) -> Option<(&'static str, Option<&'static str>)> {
        use CoreOp::*;
        Some(match self.op? {
            Add => (
                "Add compatible exact, real, or complex values. Two scalar strings concatenate without normalization or implicit conversion; string operands do not lift.",
                Some(r#"greeting := + "hello" " world""#),
            ),
            Sum => (
                "Sum numeric values in their checked domain. A sequence of strings concatenates in order, with the empty string as its identity.",
                Some(r#"joined := +/ ["a" "b" "c"]"#),
            ),
            Sub | Mul | Div => (
                "Compatible exact operands join without implicit conversion to r. Two real operands or two explicit cx operands are also supported. Ordinary division by zero is a fatal diagnostic.",
                None,
            ),
            ToComplex => (
                "Explicitly convert an exact or real value to cx, using binary64 rounding and positive zero for the imaginary component. Existing complex values are unchanged. Sequences and dense arrays keep their shape.",
                Some("roots := :cx [1q 2q]"),
            ),
            Sqrt => (
                "Square root of a nonnegative numeric value, returning r. It lifts once over sequences and dense arrays, preserving shape and using the same scalar kernel for each element.",
                Some("<< \"math\"\n\nroots := math.sqrt [1q 4q 9q]"),
            ),
            Map => (
                "A unary callback ~a->~b maps a sequence [~a] to [~b]. Mapping table rows yields a sequence; mapping dictionary values retains the keys. Dense mapping preserves dimensions. Mapping an optional or result preserves its outer constructor, skipping absence and failure. Mapping over !~a constructs !~b; the source and callback are run only when it is forced with !. Mapping a stream constructs a fresh lazy plan, like stream.map. Returned actions are never implicitly forced.",
                Some("squares := @: &(* . .) [1z 2z 3z]"),
            ),
            ContextPure => (
                "Wrap the strictly evaluated operand once in the expected optional, result, action, sequence or explicit composed-action type. A bare use without a concrete expected context is ambiguous. Action injection does not run the operand if it is itself an action.",
                Some("out : ?z := @1 42z"),
            ),
            ContextApply => (
                "Apply a contextual function to a value in the same context. Optional, result, action and Cartesian sequence apply use their existing qualified operations.",
                Some("out := @:: (?1 &(+ . 1z)) (?1 2z)"),
            ),
            ComposedWrap => (
                "Wrap an ordinary action returning Optional or Result without executing it.",
                None,
            ),
            ComposedUnwrap => (
                "Expose the ordinary suspension of a composed action without executing it. In canonical source this is not an I/O operator.",
                None,
            ),
            ContextBind => (
                "Bind a context-producing function over an optional, result, action or sequence, without adding another wrapper. Action bind remains suspended.",
                Some("next(x: z): ?z := ?1 (+ x 1z)\nout := @>> &next (?1 2z)"),
            ),
            ContextTraverse => (
                "Traverse a sequence in source order with an optional-, result-, action- or sequence-producing function. The checked context determines short-circuiting, suspension or Cartesian combinations.",
                Some("next(x: z): ?z := ?1 (+ x 1z)\nout := @>/ &next [1z 2z]"),
            ),
            ContextCollect => (
                "Collect a sequence of optionals, results, actions or sequences into the same outer context. Input expressions evaluate strictly; action payloads remain suspended until forced. Sequence collect gives Cartesian combinations, not transposition.",
                Some("collected := @// [?1 1z ?1 2z]"),
            ),
            ResultSuccess => (
                "Wrap a value in a successful result without changing its type or executing it. Context supplies the error type.",
                Some("out : z^s := ^1 42z"),
            ),
            ResultFailure => (
                "Construct a failed result from an error payload without transferring control. Context supplies the success type; use ^? for explicit propagation.",
                Some(r#"out : z^s := ^0 "not found""#),
            ),
            ResOk => (
                "Test whether a result succeeded without extracting its payload or transferring control. ^+ is its unqualified alias.",
                None,
            ),
            ResBind => (
                "Apply a result-valued callable to a successful payload, leaving a prior failure unchanged. The callable must return a result with the same error type.",
                None,
            ),
            ActionPure => (
                "Lift an already evaluated value into a suspended action. Forcing it returns the value unchanged.",
                None,
            ),
            ActionMap => (
                "Map a unary callable over a suspended action. Construction runs neither; each force executes the source, then applies the callable without forcing or unwrapping its result.",
                None,
            ),
            ActionAp => (
                "On each explicit force, execute the action producing a callable, then execute the action producing its argument, then apply the callable once.",
                None,
            ),
            ActionBind => (
                "Defer execution of an action and an action-producing continuation. On force, execute the source once and then execute the action returned by the continuation. Inner results are ordinary values.",
                None,
            ),
            ActionCollect => (
                "Suspend execution of actions inside a sequence, optional, or result. On force, execute selected actions in source order and rebuild the source structure without unwrapping any returned result.",
                None,
            ),
            ActionTraverse => (
                "On each force, visit selected sequence, optional, or result payloads in source order. Force each callback action before visiting the next payload. Construction invokes no callbacks.",
                None,
            ),
            ActionMapResult => (
                "On each force, execute the source action. Return a typed failure unchanged, or apply the callable to the successful payload and wrap its value in success. Returned actions remain suspended.",
                None,
            ),
            ActionBindResult => (
                "Suspend a fallible action and an action-producing continuation with the same result error type. On force, an existing failure is returned unchanged without calling the continuation; a success passes its payload to the continuation and forces its returned action.",
                None,
            ),
            ActionTraverseResult => (
                "On each force, call the function and force its action for each input from left to right. Collect the successful payloads or return the first typed failure unchanged without visiting later inputs. Construction invokes no callbacks.",
                None,
            ),
            ActionApResult => (
                "On force, run the function action first and the argument action second. Return the first typed failure unchanged without executing any later action, or apply the callable once and wrap the value in success.",
                None,
            ),
            ActionCollectResult => (
                "On force, run the already constructed actions in order and collect their successful payloads, or return the first typed failure unchanged without running later actions.",
                None,
            ),
            ActionMapOptional => (
                "On force, run the source. Leave absence unchanged; otherwise map a callable over the present value and wrap its result in presence without forcing it.",
                None,
            ),
            ActionBindOptional => (
                "On force, run the source; only on presence call the continuation with its payload and run the returned optional action.",
                None,
            ),
            ActionApOptional => (
                "On force, run the function action first and the argument action only on presence. Apply the callable exactly once when both values are present.",
                None,
            ),
            ActionTraverseOptional => (
                "On force, call the function on each input and run its returned optional action before visiting the next input. Return the present ordered sequence or stop at the first absence.",
                None,
            ),
            ActionCollectOptional => (
                "On force, run already constructed optional actions in order; stop at the first absence or return a present sequence of their payloads.",
                None,
            ),
            ActResWrap | ActOptWrap => (
                "Select explicit short-circuiting composition for an existing action. Share the checked suspension without forcing it.",
                None,
            ),
            ActResUnwrap | ActOptUnwrap => (
                "Expose the ordinary suspension without running it. Use explicit ! afterward to execute the plan.",
                None,
            ),
            ActResLift | ActOptLift => (
                "Lift an ordinary action without running it. When forced, run the source and wrap the returned value in success or presence.",
                None,
            ),
            ActResFromInner | ActOptFromInner => (
                "Suspend an already constructed Result or Optional unchanged, retaining typed failure provenance.",
                None,
            ),
            ActResRecover => (
                "Run the recovery handler and its returned action only after a typed failure, passing the error payload. Does not catch fatal diagnostics.",
                None,
            ),
            ActOptRecover => (
                "Run the recovery handler and its returned action only on absence, passing unit. Does not catch fatal diagnostics.",
                None,
            ),
            ActionJoin => (
                "Suspend a nested action. On each force, run the outer action and then its returned action exactly once.",
                None,
            ),
            ResJoin => (
                "Flatten one layer of nested results with the same error type. Return the original outer failure or the inner result unchanged.",
                None,
            ),
            SeqJoin => (
                "Concatenate a sequence of sequences from left to right, flattening precisely one layer without forcing values.",
                None,
            ),
            OptLift2 | ResLift2 => (
                "Map a curried callable over the left context and apply to the right context. An absent or failed left context skips the callback. A left Result failure takes precedence.",
                None,
            ),
            SeqLift2 => (
                "Map the first stage of a curried callable over every left element before applying the remaining stages to the right elements in left-major Cartesian order.",
                None,
            ),
            ActionLift2 => (
                "Suspend binary applicative combination. On force, run the left action, first callback stage, right action, then final callback stage.",
                None,
            ),
            OptAp => (
                "Apply an optional callable to an optional argument only when both are present; otherwise yield absence.",
                None,
            ),
            OptOrElse => (
                "Return the optional unchanged when present. Otherwise invoke the deferred ()->?a alternative once. Both operand expressions are evaluated strictly before selection.",
                None,
            ),
            OptFilter => (
                "Retain a present payload only when the predicate returns true. An absent input skips the predicate.",
                None,
            ),
            OptFold => (
                "Eliminate an optional using a deferred unit callback on absence or a payload callback on presence. Only the selected callable is invoked.",
                None,
            ),
            OptJoin => (
                "Remove one layer of optionality without forcing the payload. Outer absence or present absence both become absence.",
                None,
            ),
            OptZip => (
                "Pair two present payloads. If either operand is absent, return absence. Both operands are evaluated strictly.",
                None,
            ),
            OptGuard => (
                "Turn true into present unit and false into absence.",
                None,
            ),
            OptCollect | OptTraverse => (
                "Traverse or collect selected sequence, optional, or result payloads in source order, yielding absence on the first absent effect. Keep the source structure on success.",
                None,
            ),
            ResAp => (
                "Apply a callable result to an argument result when both succeeded, preserving the common error type. If both operands failed, return the first failure unchanged.",
                None,
            ),
            ResTraverse => (
                "Apply a result-valued callable to selected payloads of a sequence, optional, or result. Preserve the source structure and stop on the first effect failure.",
                None,
            ),
            ResBimap => (
                "Transform the success or the failure payload with its corresponding callable. Only the selected callable runs; a transformed failure retains the original provenance.",
                None,
            ),
            SeqAp => (
                "Apply every callable to every argument in function-major order. This is Cartesian application, not zip.",
                None,
            ),
            SeqBind => (
                "Map a sequence-producing callable in input order and concatenate its returned sequences without forcing or unwrapping their elements.",
                None,
            ),
            SeqCollect | SeqTraverse => (
                "Enumerate alternatives in source order, with the final sequence dimension varying fastest. An empty source structure gives one alternative; an empty choice gives none. seq.traverse skips callbacks after an empty choice.",
                None,
            ),
            StreamFrom => ("Share a computed immutable sequence as a replayable lazy stream. No items are pulled.", None),
            StreamRange => ("Create an exact natural arithmetic sequence from a start and length. Compute each item only when pulled.", None),
            StreamUnfold => ("Create a pull stream from an initial state and a state transition. Each present (item, state) pair advances the stream; absence ends it.", None),
            StreamIterate => ("Yield the seed first, then apply the transition once for each subsequent pull. Construction and the first pull never call the transition.", None),
            StreamRepeat => ("Yield the already evaluated value on every pull. A bounded consumer is required to terminate.", None),
            StreamMap => ("Apply a unary function to each item when requested. Returned actions stay suspended.", None),
            StreamFilter => ("Visit values in order and yield only items whose checked predicate is true.", None),
            StreamTake => ("Yield at most N items. Zero does not pull from the original stream, and a satisfied limit never reads ahead.", None),
            StreamDrop => ("Discard at most N items in pull order before yielding the suffix. Discarding still evaluates upstream work.", None),
            StreamTakeWhile => ("Yield values while the checked Boolean predicate is true. The first false item is inspected and discarded, then the upstream cursor closes.", None),
            StreamZip => ("Pull left then right per demanded pair. End at the first exhausted side.", None),
            StreamConcat => ("Drain the left stream before opening the right. Both streams are replayed per terminal.", None),
            StreamInterleave => ("Alternate left then right; after one ends drain the other. No prefetch.", None),
            StreamScan => ("Yield the seed without pulling upstream, then apply the accumulator-first callback once per demanded upstream item.", None),
            StreamWindow => ("Yield full overlapping, unit-stride windows of a positive width, on demand. Never emit a partial window.", None),
            StreamBatch => ("Group successive items into batches with a positive maximum size. At the end emit any final nonempty partial batch.", None),
            ArrowFoldUntil => (
                "arrow.fold_until PATH SEED F suspends a fold over nonempty Arrow IPC batches. F returns (next accumulator, continue). On false, the current batch is included and the reader closes without reading another frame.",
                None,
            ),
            StreamFold => ("stream.fold SEED F S folds incrementally with an accumulator-first callback. For callback-first order, use stream.foldwith F SEED S.", None),
            StreamFoldWith => ("stream.foldwith F SEED S folds incrementally, with the callback before the seed as in /:. The historical stream.fold SEED F S retains its original operand order.", None),
            RegOls => ("reg.ols X Y TOL fits by QR with the design and response first. For tolerance-first configuration, use reg.olswith TOL X Y.", None),
            RegOlsWith => ("reg.olswith TOL X Y fits by the same QR algorithm as reg.ols X Y TOL, with the relative rank tolerance first.", None),
            InferMeanci => ("infer.meanci X LEVEL computes a Student-t mean interval. For confidence-level-first configuration, use infer.meanciwith LEVEL X.", None),
            InferMeanciWith => ("infer.meanciwith LEVEL X computes the same Student-t mean interval as infer.meanci X LEVEL, with the confidence level first.", None),
            MaterializeSequence => ("Materialize a replayable stream into a sequence or ravel a dense array in logical order.", None),
            StreamCollect => ("Explicitly materialize a fresh traversal as an ordinary sequence, subject to element and memory limits.", None),
            RecMerge => ("Merge disjoint structural records in left-then-right field order. The right row may be open; an open left row requires an empty right.",None),
            RecDrop => ("Remove a named field from a structural record. The first operand must be an authored &.field selector.",None),
            RecPath => ("Construct a checked lens[S,A] from a named &.field selector. Nominal roots keep their identity.",None),
            RecThen => ("Compose paths in traversal order: outer, then inner.",None),
            RecGet => ("Read the focus of a checked record path.",None),
            RecSet => ("Replace a checked focus with a value of the same type. The original record remains unchanged.",None),
            RecOver => ("Apply a same-type callback to the focus once, rebuilding only records along the path.",None),
            RecPreview => ("Read a focus through an optional root, preserving absence.",None),
            RecOverSome => ("Update a focus through an optional root. An absent root does not invoke the callback.",None),
            ArrayGet => (
                "Read a dense-array element at one-based natural coordinates after static shape evidence proves every coordinate in bounds. Requires a direct call; use a shaped wrapper for first-class access. Dynamic access remains optional through .: or arr.at.",
                Some("<< \"arr\"\nvalue := arr.get [2n] [|10z 20z]"),
            ),
            ArrayMap => (
                "Map a unary callable over the cells of a dense array. The result keeps the dimensions and uses the callback's result as its element type.",
                None,
            ),
            ArrayRankMap => (
                "Apply a unary callable to each trailing rank-K cell of a dense array. Cells are dense views (rank-zero cells are not scalars); the result has the frame shape and does not implicitly stack array-valued callback results. arr.rank is an alias for arr.rankmap.",
                None,
            ),
            Mean | Median | Variance => (
                "Accepts only an exact numeric sequence and returns ?q, absent on empty input. The canonical stat operation also supports real samples and rank-one dense arrays.",
                None,
            ),
            StdDev => (
                "Accepts an exact or real numeric sequence and returns optional population standard deviation in ?r. Keeps the historical calculation; stat.sd uses an exact accumulator and can differ on large or closely spaced values.",
                None,
            ),
            Percentile => (
                "Takes an exact percentage in [0,100] and an exact numeric sequence. Interpolates in sorted order and returns ?q, absent on empty input. When moving an exact sample to stat.percentile, pass its percentage in q.",
                None,
            ),
            StatCumsum => (
                "Prefix sums in logical input order, or [] for an empty sample. Exact inputs produce [q]. Real inputs accumulate the exact dyadic values, rounding each emitted prefix to r without feeding that rounding back into the next sum. df.cumsum instead performs ordered scalar addition.",
                Some("<< \"stat\"\nsums := stat.cumsum [1e16r 1r -1e16r]"),
            ),
            WindowCumsum => (
                "Within each partition, add values by stable order with ordinary scalar addition and return results in original row order. This preserves the value domain, including decimal scale, and rounds r at every addition. An empty table produces []. For exact prefix accumulation before rounding real outputs, use stat.cumsum on an ordered numeric sample.",
                None,
            ),
            ArrayRankPair => (
                "Apply a binary callable to two arrays' trailing cell ranks. Broadcast only the leading frames, then call once per frame position in logical row order. Cell shapes need not match. An empty frame makes no calls.",
                None,
            ),
            ArrayStack => (
                "Stack a dense array of dense cells with the explicitly supplied cell shape, appending that shape to the outer frame. Every cell must match the shape; empty inputs still use it.",
                None,
            ),
            ArrayReduceAxes => (
                "Reduce across an ordered list of distinct one-based axes, starting from each lane's first element. The last listed axis varies fastest; empty lanes yield absence and all remaining axes stay in input order.",
                None,
            ),
            ArrayFoldAxes => (
                "Fold across an ordered list of distinct one-based axes using a supplied seed. The last listed axis varies fastest; empty lanes yield the seed and all remaining axes stay in input order.",
                None,
            ),
            ArrayContract => (
                "Contract paired one-based axes of two dense arrays with checked multiplication and ordered addition. Free axes are kept left first, then right. Contracting every axis gives a rank-zero array; two empty axis lists form a tensor product without an addition.",
                None,
            ),
            ArrayDot => (
                "Multiply and sum equal-length rank-one arrays, returning a scalar rather than a rank-zero array.",
                None,
            ),
            ArrayMatMul => (
                "Multiply rank-two arrays of shapes [m k] and [k n], returning [m n]. The contracted dimension does not broadcast.",
                None,
            ),
            ArrayGather => (
                "Gather along a one-based axis in index order, allowing duplicates. Any zero or out-of-range index yields absence; an invalid axis is an error.",
                None,
            ),
            ArrayScatter => (
                "Replace selected cells along a one-based axis without modifying the original array. The last replacement wins on duplicate indices. Invalid indices yield absence; invalid axes or replacement shapes are errors.",
                None,
            ),
            ArrayWindow => (
                "View overlapping valid windows along distinct one-based axes. Append the window dimensions in the listed axis order, without padding or copying the input payload.",
                None,
            ),
            SequenceWindowMap => (
                "Map a unary callback over full overlapping windows in source order. Width is positive, wide windows produce no callback calls, and returned actions stay suspended. A stream source builds a lazy plan.",
                Some("totals := @[] 2n &+/ [1z 2z 3z]"),
            ),
            PrefixWindowMap => (
                "Map a unary callback over nonempty prefixes, from the first item to the full sequence. An empty source invokes no callback; returned actions remain suspended.",
                Some("running_totals := @[ &+/ [1z 2z 3z]"),
            ),
            SuffixWindowMap => (
                "Map a unary callback over nonempty suffixes, from the full sequence to the last item. An empty source invokes no callback; returned actions remain suspended.",
                Some("remaining_totals := @] &+/ [1z 2z 3z]"),
            ),
            SequenceBlockMap => (
                "Map a unary callback over consecutive nonoverlapping blocks, including the last short block if nonempty. The natural width must be positive, even for an empty source. Returned actions remain suspended. A stream source builds a lazy plan.",
                Some("block_totals := @][ 2n &+/ [1z 2z 3z]")
            ),
            ArrayWindowMap => (
                "Map a unary callback over valid dense-array windows. Match one positive width with each distinct one-based axis. Window cells share the input storage, and the output is a dense array of callback values in frame order.",
                Some("<< \"arr\"\n\na := #* [3n] [1z 2z 3z]\ntotals := arr.@[] [1n] [2n] &(+/ ,.) a"),
            ),
            ArrayConvolve => (
                "Compute valid convolution over distinct one-based axes. A kernel axis corresponds to the axis in the same list position. Flipped kernel weights are accumulated in checked numeric order without intermediate windows.",
                None,
            ),
            LinEigvalsh | LinEigh => (
                "Return the ascending spectrum of a finite, exactly symmetric square real matrix. lin.eigh also returns orthonormal real eigenvectors in columns. Repeated eigenvalues keep their multiplicity; no particular basis inside a repeated eigenspace is specified.",
                Some("<< lin\na := form [2 2] [2r 1r 1r 2r]\nresult := lin.eigh a"),
            ),
            LinEigvalshRange | LinEighRange => (
                "Compute only the inclusive one-based positions LO through HI of the ascending spectrum of a finite, exactly symmetric square real matrix. Arguments are LO HI A. lin.eigh_range returns corresponding eigenvectors in columns.",
                None,
            ),
            LinEigshApply => (
                "Approximate the lowest Ritz pairs from repeated applications of a pure unary real vector operator, without constructing a dense input matrix. Arguments are N K F OPTS. Options are basis, max_restarts and tolerance; iterations counts operator applications. Accepted residuals do not certify global eigenvalue positions.",
                None,
            ),
            LinSolve => (
                "Solve A x = B. A must be square and B must be a vector or a matrix of right-hand-side columns, with the same leading dimension as A. The output keeps B's rank. Exact input returns rationals; real input returns binary64. Shape errors, singularity and nonfinite real results are linerr values. Host resource failures remain fatal.",
                Some("<< \"lin\"\n\nout := lin.solve (form [2 2] [2z 1z 1z 2z]) (form [2] [1z 0z])"),
            ),
            LinLuSolver | LinQrSolver | LinCholeskySolver => (
                "Factor a checked real matrix once and return a reusable unary solver. Apply the solver with @ to a vector or a matrix of right-hand-side columns. Each solve preserves the RHS rank and keeps domain errors in linerr; resource failures remain fatal. The QR factory takes a relative rank tolerance before the matrix.",
                None,
            ),
            MathSin => (
                "Sine of a finite binary64 angle in radians. Exact operands require explicit :r conversion; ordinary literals can acquire r from context.",
                Some("<< \"math\"\n\nout := math.sin 0r"),
            ),
            ArrayForm => (
                "The shape is a sequence of natural dimensions. Its volume must equal the source element count; a mismatch is fatal. The source is a sequence or dense array in logical row order.",
                Some("matrix := #* [2n 2n] [1z 2z 3z 4z]"),
            ),
            ArrayReshape => (
                "Construct a dense array from a shape and a sequence. Shape dimensions are natural numbers, and their volume must match the input sequence length.",
                None,
            ),
            ArrayShape => (
                "Return the dimensions of a dense array as [n], including [] for rank zero.",
                Some("shape := #. (#* [2n 2n] [1z 2z 3z 4z])"),
            ),
            CheckedDiv => (
                "Check scalar division and return a result with the numerr error type. Unlike /, a zero divisor is a recoverable error here.",
                Some("<< \"math\"\n\nout := math.div 1q 0q"),
            ),
            CheckedSqrt => (
                "Check scalar square root, including wide exact input. Negative radicands and nonfinite results return range in r^numerr.",
                Some("<< \"math\"\nvalue := math.sqrt_checked -1q"),
            ),
            CheckedLn | CheckedLog => (
                "Check a scalar real logarithm. Nonpositive arguments, an invalid base, and nonfinite results return range in r^numerr.",
                None,
            ),
            CheckedExp => (
                "Check scalar real exponentiation e^x. Nonfinite results return range in r^numerr; finite underflow to zero is allowed.",
                Some("<< \"math\"\nvalue := math.exp_checked 1000r"),
            ),
            Reduce => (
                "Reduce left-to-right with a binary callback ~a->~a->~a, seeding from the first value. An empty lane yields absence. A dense reduction yields optional elements, without executing returned actions.",
                Some("total := @/ &+ [1z 2z 3z]"),
            ),
            ArrayReduce => (
                "Reduce along the specified one-based axis using a binary callback ~a->~a->~a, seeding each lane from its first value. Empty lanes yield absence; the result is a dense array of optional elements.",
                None,
            ),
            ClockNow => (
                "Construct a wall-clock observation returning signed Unix-epoch nanoseconds as z^ioerr when executed.",
                None,
            ),
            ClockMonotonic => (
                "Construct a monotonic observation returning n^ioerr nanoseconds from a host-specific origin when executed.",
                None,
            ),
            IoPrint => (
                "Construct an action returning ()^ioerr when executed. Constructing the action does not print; use ! inside an effect context.",
                Some("!^ =>\n    ! print \"hello\""),
            ),
            CsvRead => (
                "Construct a suspended read action. In a checked table context, use its closed named schema to validate the header and convert cells. Without that context, produce a raw string grid. Both return csverr failures.",
                None,
            ),
            CsvWrite => (
                "Construct a suspended write action for a supported named table schema. Retain schema field order and report an existing destination without overwriting it.",
                None,
            ),
            CsvDecode => (
                "Decode in-memory UTF-8 CSV using a contextual #row^csverr annotation for a closed named schema. Does not open a file.",
                None,
            ),
            CsvEncode => (
                "Encode a supported named table as CSV text in schema order, returning s^csverr without writing a file.",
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
