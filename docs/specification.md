# Flux language reference

**Draft 0.89 Economia II**

Normative language and library rules, with reference implementation limits
identified separately. See [examples](../examples/README.md),
[Rust implementation](implementation.md) and [changes](../CHANGELOG.md).
Code blocks marked `flux` are complete files that check under the default
syntax. The labeled grammar, schematic fragments and REPL input are not
standalone source files.

## Source, grammar and layout

Source is UTF-8. Identifiers match `[a-z][a-z0-9_]*`; `_` is a wildcard.
Syntax outside string and character literals and comments is ASCII.
Qualified names (`csv.read`) and selectors (`.reading`, `.1`) have distinct
tokens. Longest applicable token wins: `-2z` is a literal, `- 2z 1z` a call.
Strings use double quotes and characters single quotes. Escapes include
`\n`, `\t` and `\u{HEX}` (a Unicode scalar); unescaped controls are forbidden.
Literal characters are not normalized. A character literal holds exactly one
Unicode scalar, not one grapheme cluster. Direct bidirectional control
characters are rejected in all source, even in comments; use Unicode escapes
for intentional bidirectional control inside escaped literals.
Booleans are `0b` and `1b`. Outside literals, `--` starts a line comment;
standalone `---` is a documentation convention. `{-` opens a block comment,
which ends at its matching `-}` and may span several lines. Block comments
nest, so `{- outer {- inner -} outer -}` is one comment. Inside a block
comment, only the nested opening and closing markers have special meaning;
quotes and `--` are ordinary text. Inside a line comment, block markers are
ordinary text. An unclosed block comment is an error at its opening marker.
Comments separate tokens without affecting execution; comment-only lines
do not start layout items. A block comment's contents, including line breaks
and tabs, do not contribute layout boundaries or indentation. Code after
its closing marker continues the logical line containing its opener.
String and character contents retain comment markers as data, while
interpolation fields follow ordinary comment rules.

### Raw and multiline strings

Attach one or more hashes to the opening double quote for a raw string,
and place exactly as many just after its closing quote. Backslashes are
ordinary characters. To include a would-be closing fence in the body,
choose a different number of hashes. A single-line raw string cannot
contain a direct line break. For cardinality, separate the operator from
the ordinary string: `# "hello"`, not `#"hello"#`.

```flux
path := #"C:\Users\Documents"#
pattern := #"\d{4}-\d{2}-\d{2}"#
example := ##"A string containing "# inside."##
query := """
    SELECT customer_id,
           SUM(revenue)
    FROM transactions
    GROUP BY customer_id
    """
raw_query := #"""
    -- This is SQL text, not a Flux comment.
    SELECT '\w+'
    """#

!^ =>
    ! print (path, pattern, example, query, raw_query)
```

An immediate line break after three opening double quotes starts a
multiline literal (ordinary or hash-fenced). The closing delimiter is the
first non-space text on its line. Its indentation determines the number
of ASCII spaces removed from every content line. Truly empty lines need
no indentation; any other underindented line is an error. Tabs after
the margin and relative indentation stay in the content. The line break
after the opener and the one immediately before the closer are not part
of the value; other authored LF, CRLF or CR bytes are preserved. Escapes
are processed in the ordinary form only. The layout engine ignores
delimiters, indentation, arrows and comments inside the literal. Module
paths still use ordinary single-line quoted strings.

Pre-Textus code can spell cardinality as `#"hello"`. To preserve that
meaning, write `# "hello"`; see the [migration guide](migration.md)
for safe conversion.

### Checked interpolation

Attach `$` to an ordinary or triple-quoted opening delimiter: `$"text {EXPR}"`
or `$"""`. The latter follows the multiline opening and closing margin rules.
Each field contains exactly one ordinary pure expression in the containing
lexical scope. Fields are evaluated once, from left to right. Only checked
scalars have implicit rendering; a field does not execute actions, unwrap
Optional or Result values, or render arbitrary aggregate values.
Write `{{` and `}}` for literal braces; braces in ordinary strings remain literal.
Within a field, quotes, comments and delimiters follow the ordinary expression
grammar. Outside a field they are string data. In canonical syntax, write a
separate pipeline placeholder and string with a space (`$ "..."`), not as an
attached interpolation opener. Apply the same separation when reviewing
pre-Textus pipeline source.

```flux
name := "Flux"
version := 45n
!^ =>
    ! print $"{name} version {version}"
```

### Formatting functions

Attach `&` to a quoted template to construct an ordinary pure curried function.
A hole `{}` introduces a new parameter in text order; `{:s}` requires a string
parameter, and `{:z}` requires an integer. A parameter without an annotation
needs a concrete scalar type from context. Each argument is supplied once; a
repeated indexed hole renders that argument again without reevaluating it.

Use `{2:s}` or `{2}` to select argument 2. Indexed templates must use all
indices from 1 up to the highest, may repeat an index, and cannot mix indexing
with anonymous holes. Repeated type annotations must agree. A formatting
function needs at least one hole and accepts at most 64 arguments. Braces are
escaped by doubling them, as in interpolation.

```flux
greet := &"Hello, {:s}!"
!^ =>
    ! print @ greet "Ada"
    ! print @@ &"{2:s}, {1:s}" ("Ada", "Lovelace")
```

A format hole may also give a fixed width and precision, as in `{:s:<12}`,
`{2:r:^12.3}` or `{:>8}` (infer the type). Width is a minimum of 0 through
4096 Unicode scalars, padded with spaces: `<` left, `>` right (the default),
or `^` centered, with any extra space on the right. Precision is 0 through
1024: for `s`, keep the first N Unicode scalars; for `r`, render N fractional
digits, rounded to nearest with ties to even. Other types do not support
precision. Omit width with `.N` alone. Counts are ASCII decimal digits.
Interpolation expressions do not have a separate formatting mini-language;
apply a formatting function explicitly.

### Canonical declaration forms

Use tacit declarations for direct prefix compositions, and name
parameters when they clarify the computation. Neither form derives
direct arity from the inferred type.

| Form | Contract |
| --- | --- |
| `x := EXPR` | Bind an immutable value. A function value is invoked with `@` or `@@`, not direct prefix application to the binding. |
| `(x, y) := EXPR`, `.{x, field := y} := EXPR` | Evaluate one RHS and bind the named fields immutably. The pattern must match every value of the checked type. |
| `f => BODY`, `f/N => BODY` | Declare a direct callable. An explicit N fixes the input count; otherwise lexical evidence determines it (unary by default). |
| `f(x, y) := EXPR` | Declare a direct callable. The parameter list determines its arity. |
| `t :: SCHEMA` | Declare a nominal record or sum type, optionally with type parameters. |
| `f/N := EXPR` | Declare a direct callable backed by any expression whose checked type supports N curried applications. |

The following grammar describes declaration heads. Quoted punctuation
denotes source tokens; unquoted brackets enclose optional syntax and
unquoted braces denote repetition.
An indented body and its item boundaries follow the [layout rules](#restricted-offside-syntax).
See [types](#types-and-inference) for annotations and qualifiers.

```text
declaration     = value | destructuring | named | tacit | nominal | callable-value ;
destructuring   = ( tuple-pattern | record-pattern | dense-vector-pattern ) ":=" expression ;
dense-vector-pattern = "[|" binding-pattern { binding-pattern } "]" ;
value           = name [ ":" TYPE ] ":=" expression ;
named           = name "(" parameters ")" [ ":" TYPE ] [ qualifiers ] ":=" expression ;
tacit           = name [ "/" arity ] [ ":" TYPE ] [ qualifiers ] "=>" tacit-body ;
nominal         = name [ "[" type-parameters "]" ] "::" schema ;
callable-value  = arity-head ":=" expression ;
arity-head      = name "/" arity [ ":" TYPE ] [ qualifiers ] ;
parameters      = parameter { "," parameter } ;
parameter       = name [ ":" TYPE ] ;
```

A file contains imports, exports, declarations and an optional final
anonymous action. Libraries have no entry; `main` is not special. Type
and value namespaces are distinct. Named parameters are either all
typed (several may share a type, as in `add(x, y: z): z`) or all
unannotated. A declared result needs typed parameters; qualifiers
require a complete signature.
In `f/N`, keep the name, slash and unsuffixed N (1–64) adjacent.
Exported callable arity is separate from the type.

Use four spaces per level, vertical operands for long expressions, and
aligned guards and fields. The [formatter](#native-environment) preserves
tokens, parentheses, literals and comment wording; formatting is
idempotent and is not migration.

### Irrefutable bindings

A tuple or record pattern can bind several immutable values from a single
expression. Patterns can nest. Use `_` to discard a slot, a bare record
field to bind its own name, or `field := PATTERN` to rename or decompose it.

```flux
(.{account, amount := due}, (_, paid)) :=
    (.{account := "Ada", amount := 10z}, (99z, 8z))
variance := - due paid
```

The right-hand side evaluates once. A tuple fixes the exact arity; a record
requires only the fields it lists. The checked pattern must be irrefutable:
constructor tests, scalar literals and sequence lengths are not binding
patterns. Duplicate fields or names and patterns with no bindings are
rejected. Root bindings are values; expose them through separately typed
exports when a module signature is required. Block bindings enter scope
after their right-hand side; callable values still use explicit application.

A declaration may instead bind a dense vector whose exact rank-one extent is
proved by shape checking. Each pattern slot consumes one element in order:

```flux
[|b_norm c_norm d_norm] := / [|6q 8q 10q] 2q
```

The right-hand side still evaluates once. Bindings use the array's element
type, and wildcard slots count toward the required extent. Rank zero, higher
ranks, unknown extents, sequences, and mismatched widths are not admitted;
this syntax does not introduce optional or failing structural matching.
Shape-refined parameters and shape-preserving operations can establish the
proof without explicit indexing. Dense-vector patterns are declaration heads,
not nested array patterns or comprehension generators.

Named sequence, table, dictionary, stream and contextual generators accept
the tuple and record patterns before `:`, for example
`[+ x y ; (x, y): [(1z, 2z) (3z, 4z)]]`. Pattern bindings are in scope in
subsequent qualifiers and the projection, but not in their own source.
The existing generator callback checks the shape and binds each reached
item; no new filter, cardinality policy, force, or materialization stage is
introduced. Dense comprehension axes retain their single-name grammar.

### Ordo canonical syntax

Use newlines between computational items, commas in compact data, and
`|` before array dimensions (`array[z | 2 4]`; rank zero `array[z |]`).
An authored semicolon separates stages inside a
[comprehension](#sequence-comprehensions). It is not a canonical
statement, record-field, or dimension separator. In comments and literals
it remains ordinary text.

The CLI, formatter, REPL, and Rust embedding APIs admit canonical syntax
for both the root source and its imports. Computational scopes use
indentation, not authored braces or inline `=> (...)`. Braces still
delimit data and types. Older grammars can only be read for explicit
[migration](migration.md), not for ordinary checking or execution.

Genuine builtin uses of `^`, `^/`, `&:`, and
unqualified `take`, `drop`, `slice`, `flat`, and `tr` require the
[replacement spellings](#canonical-spelling-and-compatibility).
Shadowed names, qualified members such as `stream.take`, and caret
type and failure forms are unaffected.

### Restricted offside syntax

A line-ending `=>` opens an indented block. The first significant line
sets the margin; aligned lines start items, deeper lines continue
expressions or open bodies, and a dedent closes the block. Indent with
spaces, not tabs. Blank lines and comments do not start items; arrows in
literals or comments are text. Explicit delimiters protect their
contents from the surrounding margin. Layout does not change arity,
value requirements or effect boundaries. Write `= >` to separate the
comparison tokens.

| Offside opener | Body |
| --- | --- |
| `=>` | Pure computation ending in a value |
| `? =>`, `?= EXPR =>`, `^= EXPR =>` | Guard, match and recovery arms |
| `\| =>` | Pipeline stages with explicit `$` |
| `\|> =>`, `\|>> =>` | Unary tacit stages, with ordinary application or contextual bind |
| `! =>`, `^ =>`, `!^ =>` | Suspended action, typed failure scope and suspended fallible action |
| `& =>`, `&N: =>` | First-class tacit function |
| `@ =>`, `@. =>`, `@, =>` | Generalized fork, composition and pairing in a tacit body |
| `. =>`, `record =>` | Structural or nominal record fields |

An indented `:=` body may contain local declarations and a final value;
deeper operands of one prefix expression need no block. A dedent before
all operands is an error. Indent fields or variants after `::` to omit
type braces. Group arrow-bodied match or recovery subjects to separate
them from the arms. An arrow body can set its own margin within a tuple,
sequence or table; sibling elements do not fill its unfinished calls.

```flux
sq/1 : z -> z => * . .

total := | =>
    .. 1z 5z
    @: &sq $
    +/ $

!^ =>
    ! print total
```

This prints `55`; see [fallible action tails](#combined-fallible-actions)
for the final statement's propagation rule.

### Concordia source migration

For older arithmetic and collection names, see the
[canonical replacement table](#canonical-spelling-and-compatibility)
and the [intermediate converters](migration.md#intermediate-conversion-targets).

### Ordo source migration

For authored computational braces and semicolon separators, see the
[migration guide](migration.md). Canonical braces delimit data and types;
offside blocks delimit computational scopes.

### Brevitas forms at a glance

Draft 0.72 records the ten merged Brevitas steps. The crosswalk below
compares their compact notation with the earlier forms. A name shown in
an example stands for a binding with the required checked type.

| Step | Earlier or expanded form | Compact canonical form | Boundary |
| --- | --- | --- | --- |
| B.01 [Abstractio II](#ordinary-callback-positions-and-counted-application) | `@: &sq xs`, `@: &(* _ 2z) xs`, `@@ f (x, y)` | `@: sq xs`, `@: (* _ 2z) xs`, `@@2 f x y` | Shorthand is lexical and restricted to registered positions, including the callee of `@`, `@@`, and `@@N`. |
| B.02 [Compositio II](#expressions-and-evaluation) | `\| =>` with explicit `$`; nested `@>>` calls | `\|> =>`, `\|>> =>` | Unary stage scopes; the monadic form binds the checked context without executing an Action. |
| B.03 [Forma III](#dense-arrays-and-indexed-sequences) | `#* [2n 2n] [1z 2z 3z 4z]`; `array[z \| 2 2]` | `[\|[1z 2z] [3z 4z]]`; `[\|z \| 2 2]` | Rectangular rows only. Use `#*` for computed and rank-zero shapes. |
| B.04 [Axes](#attached-axis-and-rank-qualifiers) | `arr.fold 1n &+ 0z a`; `arr.rankmap 1n &f a` | `/:[1] + 0z a`; `@:[1] f a` | Axis and rank entries are static literals; cell ranks are not inferred from a callback. |
| B.05 [Structura II](#collections-records-and-tables) | `.value (.latest x)`; `.{site := site}` | `.latest.value x`; `.{site}` | `.=` and `.@` change a named record field immutably; no automatic contextual traversal. |
| B.06 [Relatio](#shared-key-joins-and-grouped-summaries) | `*= &.account &.account a b`; `df.agg KEY SUMMARY TABLE` for curried key-and-group summaries | `*=: .account a b`; `=:/ KEY SUMMARY TABLE` for a unary group summary | A computed shared key is constructed once; join order is unchanged. The group operators are not interchangeable: `=:/` passes only the group and returns fields `key` and `summary`. |
| B.07 [Fluxus III](#lazy-sequences-and-bounded-batches-fluxus) | `stream.take n s`; `query.sort F 0b Q` | `[: n s`; `>: F Q` | The checked source selects the operation. Streams remain lazy, queries deferred, and terminal operations explicit. |
| B.08 [Monas V](#derived-contextual-operations) | binary `opt.lift2 &+ a b`; `actres[e,a]` and `! (actres.unwrap x)` | `@::2 + a b`; `!<a^e>` and `! x` in an action block | Contextual lifting preserves operand order and the context; forcing still requires `!`. |
| B.09 [Testimonia IV](#nominal-contextual-instance-declarations) | per-capability registrations; explicit constructor qualifiers | `instance OWNER ::` with symbolic roles; a full signature ending in `\| _` requests constructor qualifiers | Roles name checked local callables, not inline bodies. Ordinary class constraints stay explicit. |
| B.10 [Concordia III](#source-modules-and-native-namespaces) | `<< "math"`; `>> (f, g)` | `<< math`; `>> f g` | Expanded forms remain valid. Source module paths still require quotes. |

For runnable comparisons, see the [pipeline](../examples/basics/pipeline.flx),
[axis reduction](../examples/mathematics/axis-reduction.flx), and
[composed actions](../examples/io/composed-actions.flx) examples. Use
`flux doc NAME` to inspect a registered operation and its reported
constraints.

### Brevitas spelling changes

Compact exports and unquoted native imports are optional; quoted source
paths and parenthesised export lists do not need conversion. When
[migrating older source](migration.md), review lexical boundaries that
cannot safely be inferred from syntax alone.

Review adjacent selectors before switching historical source to canonical
Brevitas. In older source `.outer.inner root` was two prefix selectors,
equivalent to `.outer .inner root`. In canonical Brevitas it instead
denotes a single attached path, equivalent to `.inner (.outer root)`.
Separate the two old selectors with whitespace to preserve their order.
Review other adjacent independent operators before applying longest-match
admission of new compound symbols. For example, write `+/ [1z 2z]` for a
sum over a sequence literal, not the attached axis form `+/[1z 2z]`.
Keep literals and comments unchanged.

In a registered callback position, group a computed function such as
`@: (make 1z) xs`; an ungrouped callable head is reified by the
canonical parser. A lone `.` inside the group marks a tacit section.
When it is an identity function value passed into an ordinary computed
callback, write `@: (make &.) xs` explicitly. Explicit `&` remains valid
for callable references; do not mechanically remove it from ordinary
function-valued expressions. For example, the explicit pipeline mask
`?: (.keep $) $` groups the computed column; `?: .keep $` instead
selects a row callback. Neither spelling implicitly forces an effect.

## Expressions and evaluation

Calls are strictly prefix. Parentheses group an expression; `()` is unit,
`(a, b)` a tuple of at least two elements, and `[a b]` an ordered sequence
without commas. `:=` binds immutably. Operands evaluate left to right,
including strict Boolean `&&` and `||`. Control forms are exceptions:

- `? CONDITION YES NO` evaluates only the selected branch.
- `? =>` introduces ordered guard lines of the form `CONDITION : VALUE`.
  Only the selected value is evaluated. A final `_ : DEFAULT` is required.
- `?? FALLBACK OPTIONAL` evaluates OPTIONAL first and FALLBACK only on absence.

A pure block ends in a value. An indented `| =>` pipeline runs its
source once, then one or more stages, returning the last value.
`$` denotes the preceding value in stages only. See
[pipelines](../examples/basics/pipeline.flx).

Use `|> =>` when each stage is a unary tacit transformation. A value
pipeline writes an ordinary source expression first; a pipeline inside a
unary tacit body starts with that body's input instead.

```flux
sum_large_squares => |> =>
    @: (* . .)
    ?: (> . 100z)
    +/

total := |> =>
    .. 1z 100z
    sum_large_squares
```

Each stage is parsed independently as a unary tacit expression and
receives the entire preceding value once. The source is evaluated
before constructing any stage; each stage's captures are evaluated
before calling that stage and after the preceding stage completes.
These pipelines do not bind `$` or implicitly unwrap a contextual value.
When expanding them by hand, bind the source and intermediate results
to names if callback construction has observable consequences. Nesting
strict prefix calls can construct a later callback sooner.
The implementation admits at most 24 stages after the source, subject
also to the lowered expression depth limit.

Use `|>> =>` for the same notation with checked `@>>` at each
connection instead of ordinary function application. The source (or
the input of a reusable unary function) is already contextual, and
each callback returns the same context. A Result retains the same
error type. Optional absence and typed failure skip the continuation
according to `@>>`'s contract; constructing an Action pipeline does
not execute it. Ordinary positional and contextual operations are
unchanged.

A short pipeline can instead attach a parenthesized body to its opener.
Separate the source and stages with semicolons, and do not add a trailing
semicolon. An ordinary expression writes a source; only a reusable
tacit `|>(...)` or `|>>(...)` begins with the function input. The explicit
form `|(...)` binds `$` in its later stages. It requires a top-level
semicolon inside the parentheses; without one, `|(X)` still means
absolute value of the grouped operand.

```flux
total := |>(.. 1z 100z; sum_large_squares)
sum_large_squares => |>(@: (* . .); ?: (> . 100z); +/)
next(x: z): ?z := ?1 (+ x 1z)
next_twice => |>>(next; next)
multiple := |(3z; + $ 1z; * $ 2z)
```

Compact and offside bodies share the same scopes, ordinary versus contextual
application, and execution barriers. Parentheses must touch the opener;
nested delimiters keep their own separators. For a sequence whose first
element is `|(...)`, separate the opening `[` from `|` so `[|` is not read
as a dense-array opener.

The reserved source symbol `%%` can name an ordinary callable with an
explicit adjacent arity. It introduces no precedence or infix grammar and
does not replace the built-in `%`. It is a local declaration unless
exported explicitly; write `>> %%` in the providing source module
and `alias.%%` after importing it. Reify with `&%%` or
`&alias.%%`. Attached derivatives use the same fixed-arity rules as
named callables.

```flux
%%/2 : z -> z -> z => +
sum := &%%
value := %% 4z 3z
```

Canonical lexing reserves an attached run of exactly two percent signs
for this spelling. Write `% %` for two adjacent primitive uses.
Longer percent runs are not additional source operators. An older source
file using the compact pair as two primitive tokens needs a separating
space.

## Tacit function algebra

Declare a directly callable function without naming its inputs:

```flux
sq => * . .
cube => * . sq
fourth => sq sq
affine => + (* _ _) _
difference => -
```

In canonical source, `name => BODY` takes its direct arity from the
body's lexical input evidence: highest positional index, number of
holes, the arity of a complete bare callable, or a modifier's fixed
invocation arity. Bare `.` requires one input; absent evidence defaults
to unary. Types do not resolve inconsistent arity evidence. Forward
bare aliases resolve before operand parsing; a bare-alias cycle needs
an explicit arity on one member.

In `name/N => BODY`, N fixes both direct operands and tacit inputs.
Keep it when ignoring inputs (`first/2 => $1`, `constant/3 => 42z`) or
returning a residual function (`difference/1 => -`). Pre-Numerus source
used an implicit unary default; when migrating, write that arity explicitly
if lexical inference would otherwise change it.

The body can be inline or indented. A line-ending `Name =>` in
expression position constructs a nominal record only if Name resolves
to its constructor. Direct operands run once left to right before body
construction; partial application does not evaluate captures early.
See [direct calls](../examples/tacit/callable.flx) and
[an imported callable](../examples/modules/callables/demo.flx).

### Inputs, constants and captures

In a unary tacit body, `.` is the input; in ordinary expressions it is
the first-class identity (`&.` is also accepted). Selectors `.field`
and `.1` remain distinct. `$1` through `$N` use adjacent unsuffixed
indices; bare `$` is for pipelines. Each canonical tacit `_` consumes
a distinct input in written order: `* _ _` multiplies two inputs, while
`* . .` squares one. Use indices for repeated or reordered inputs;
holes cannot mix with identity or indices in one input scope.

Grouping and indentation do not reset numbering. Nested anonymous
functions and callback slots start new input scopes; ordinary computed
captures contribute no input evidence. Other uses of `_` in patterns
and types are unchanged. Tuples remain single arguments.

Numerical, string, character, Boolean and unit literals are constant
branches and use ordinary literal typing. A name is not an implicit
constant. Write `@= EXPR` to capture a pure ordinary expression, including
a lexical value. Captures run once in source order at construction, not
at branch invocation. They cannot read the tacit positional arguments.
If a lazy conditional skips a branch, construction still evaluates its
captures. A returned action stays suspended. Expansive captures block
generalization.

### Branches and application

A callable of known arity at the head of a delimited tacit expression
can combine branches directly. In an operand position, a bare callable
or function value is a complete branch, applied to the enclosing inputs
in order. For example, `+ sq sq` adds two squares of the same input;
`+ (sq sq) .` adds its fourth power to the input; `+ sq (sq .)` adds two
squares. `+ sq sq .` has an excess operand. A bare head without written
operands also acts as a branch: `difference => -` inherits two inputs
from `-` and subtracts the second from the first.

Parentheses delimit a nested application. In a vertically laid-out
application, each child margin delimits one branch. Use `@, =>` or
`@. =>` to open an explicit list of branches instead of relying on
legacy hanging operands after an anonymous combinator:

```flux
<< "math"

sq : q -> q => * . .
norm : q -> q -> r =>
    math.sqrt
        +
            sq $1
            sq $2
```

Declarations, imports, builtins, constructors and selectors supply head
arities before inference. Use a general fork for a function value or
other combiner without known syntactic arity:

```text
@ =>
    COMBINER
    BRANCH
    ...
```

The first operand denotes the function itself. The other 1–64 operands
are branches; each runs exactly once, left to right, before curried
application of the combiner. An ordinary nonnullary constructor may be
a branch or a combiner. Effect execution is not a tacit operand.

### Composition and products

| Form | When invoked |
| --- | --- |
| `@. F G` | Apply F to the result of G on the inputs. |
| `@. =>` | Stack 2–64 functions on separate lines; invoke the lowest first. |
| `@, F G` | Apply F and G to the same inputs, left to right, and return a pair. |
| `@, =>` | Stack 2–64 branches; return their results as a tuple in source order. |
| `@& F G` | Apply the unary functions to the respective fields of one pair input. |
| `@* F G H` | Evaluate G and H once on the inputs, then combine their results with F. |
| `@? F H` | Compatibility hook for `@* F . H`; prefer writing the identity branch. |

Composition order does not reverse capture order. Selectors can compose
without naming the input: `.x (.1 .endpoints)` gets the first endpoint's
x coordinate. See [projection](../examples/tacit/projection.flx),
[branching](../examples/tacit/forks.flx) and
[generalized forks](../examples/tacit/generalised-forks.flx).

### Applicatio: application modes and attachments

An attached unsuffixed count fixes the number of operands at parsing time.
The checked type selects the operation's admitted domain, not its arity.

| Form | Operands | Contract |
| --- | --- | --- |
| `@`, `@@`, `@@N` | Callable plus one value, a tuple, or N values | Direct application |
| `@:N` | Callable and N sequences or N dense arrays | Equal-length sequence pairing or trailing-axis dense broadcast |
| `@::N` | Callable and N contexts | Existing applicative sequencing, Cartesian for sequences |
| `@*:N` | Callable and N dense arrays | Scalar Cartesian map, concatenating input shapes |
| `@:[r s …]` | Callable and one dense array per rank | Broadcast only the leading frames; trailing cells remain boxed arrays |
| `@.N`, `@>.N` | N callables | Ordinary or contextual composition |
| `@,N`, `@&N` | N callables | Shared-input fan-out or componentwise tuple transformation |
| `@*N` | An N-argument combiner and N branches | Evaluate branches on the shared input and combine results |
| `@~[i j …]` | Callable | Apply it to the invocation arguments in the specified one-based order |

The narrowest width bound is 63 data operands for forms that also carry
a callback slot; direct counted application supports 64. A permutation
must use every index exactly once. Counted constructors evaluate callable
operands in written order; chains invoke the rightmost callable first,
whereas tuple products and fork branches evaluate left to right. Contextual
composition does not force an action.

Aligned sequence inputs must have the same length, and dense shapes must
broadcast, before any element callback runs. Dense Cartesian mapping
visits the logical contents of the rightmost array fastest. Both produce
results in logical order, including when an operand is a view. Admission and
the ordinary work, memory, depth, and cancellation contracts still apply.
Rank zero in a qualifier supplies boxed rank-zero cells instead of scalar
mapping. Named operations remain available for computed configurations.

`F@:` derives aligned mapping from a lexically known callable's width.
`F@>` and `F@>/` derive unary bind and traversal, and `F@[r …]` attaches
cell ranks. The first rank immediately follows the opener in a derivative,
as in `F@[1 0 2]`. `F@` retains its previous unary map and N-ary applicative
semantics. These are selected derivatives, not permission to stack arbitrary
modifiers. A registered intrinsic reducer can be rank-lifted, for example
`+/@[1] matrix`.

The [0.87 migration](migration.md#convert-to-the-current-draft) preserves old computed
callee grouping. Existing named constructors with distinct capture timing
are not silently translated to deferred tacit computations.

### Explicit optional projection paths

`.customer?.address?.city ROOT` enters exactly the Optional fields marked
by an attached `?.`. The root is evaluated once; an absent marked field
skips the remainder and produces absence. Several marked boundaries share
one Optional result. An unmarked Optional endpoint remains a payload, so
additional nesting is preserved. The notation works as a unary callable,
including a registered callback or an explicitly reified path. It is not
a writable lens.

A separate question-mark condition must be separated, as in `.field ? …`;
the attached spelling marks an Optional boundary.

### Executing and propagating a typed result

Inside a fallible action scope, `!^ ACTION` means `^? (! ACTION)`.
It forces the action once, yields the successful payload, and propagates
recoverable failure to the current fallible boundary. Fatal diagnostics
remain fatal. The `!^ =>` block opener is unchanged.

### Ordinary callback positions and counted application

In canonical syntax, a lexically resolved callable or projection in a
registered callback position denotes its function value. For example,
`@: sq xs`, `@/ + xs` and `>: .date rows` are equivalent to spelling
their first operand with an explicit `&`. This is determined by the
operation and lexical scope, not by type inference; a name shadowed by
a value retains that value. Plain function references outside these
positions still use `&`.

A parenthesized section in a callback position abstracts over its own
inputs, for example `@: (* _ 2z) xs` and `?: (> . 100z) xs`. Sections
use the ordinary tacit input rules. Parenthesized expressions without
tacit input syntax can compute function values, for example
`@: (builder 3z) xs`. Write `&.` to supply identity as an ordinary
value rather than use a section input.

A named source callable can register a unary callback operand explicitly
using an attached `/1` on the parameter and a function-type annotation:

```flux
apply_one(f/1: z -> z, x: z): z := @ f x
inc : z -> z => + . 1z
demo := apply_one inc 3z
via_tacit => apply_one (* _ 2z) .
```

The marker changes the *call-site* grammar, not the body binding: `f`
remains a function value. Marked operands accept reification and unary
sections; group an expression that computes a function value. The role
travels with exported callable arity through source imports and aliases
and is shown by `flux interface`. Unmarked function-typed parameters
still consume ordinary prefix operands. Source declarations do not infer
the role from types or gain implicit source insertion. This form currently
supports unary callback slots on named declarations only.

`@@N F X1 … XN` supplies 2–64 arguments to a first-class function
without written tuple punctuation. The unsuffixed integer must be
attached to `@@` and fixes the operand count before checking.
`@@2 F X Y` has the same evaluation order as `@@ F (X, Y)`: the
function and arguments are evaluated left to right before invocation.
The callee positions of `@`, `@@`, and `@@N` all admit callback
shorthand. A bare callable of positive arity or a bare selector denotes
its function; a shadowing value is still an ordinary binding. Group a
computed callee, as in `@ (builder 3z) x`. Explicit references such as
`@ &increment x` remain valid. To translate old ungrouped computed callees
use [checked migration](migration.md) from draft 0.87.

### Contextual operators

The callback position names a function, rather than applying that
function to the enclosing inputs:

| Body | Operation |
| --- | --- |
| `@: sq` | Map `sq` over the unary input. |
| `@: sq $2` | Map `sq` over the selected input. |
| `?: (> . 0z)` | Filter the unary input with a positive element predicate. |
| `@/ *` | Reduce the unary input without a seed; the result is optional. |
| `/: + 0z`, `\: + 0z` | Fold or scan the unary input using a seed. |
| `@[] 3n +/` | Apply the sum callback to each full width-three window of the unary sequence input. |
| `? (> . 0z) . -:` | Evaluate the condition, then only the chosen branch. |

Qualified native calls (including import aliases) keep their registered
callback positions and arities; source-module calls preserve declared
unary roles and treat unmarked operands as branches. A qualified fold still takes a one-based axis:

```flux
<< "arr"
axis_total : array[z] -> array[z] => arr.fold 1n + 0z
```

Write the source branch explicitly when the body has multiple inputs.
The ordinary operation's types, evaluation order and failure rules
still apply.

### Anonymous tacit arity

`&(BODY)` constructs a first-class function with inferred arity;
`&N:(BODY)` fixes it (1–64). Keep the prefix punctuation adjacent.
Parentheses delimit one tacit body, not a tuple or call. For example,
`&(- $2 $1)` subtracts the first argument from the second and
`@: &(* . .) xs` maps a square callback. Layout equivalents
`& =>` and `&N: =>` use the same lexical, capture and generalization
rules. Historical braced anonymous functions and forks are not canonical.

Omit the unary source to build reusable transforms:
`&(@: sq)`, `&(?: (> . 0z))`, `&(@[] 3n +/)`, `&(@[ +/)`,
`&(@] +/)`, `&(@][ 3n +/)` or `&(/: + 0z)`. A previously
bound function in a registered callback slot is the callback in all
body forms. An inferred unary anonymous body defers reading a captured
local callback until invocation, so an empty input does not read an
uninitialized local. Use `@=` for a computed configuration or callback:

```flux
width := 3n
rolling := &(@[] (@= width) +/)
```

Use a nested explicit-arity function for a combiner with independent
inputs. See [multiple inputs](../examples/tacit/nary.flx) and
[partial application](../examples/tacit/partial.flx).

### Combinators outside tacit blocks

`@. G H`, `@, F G` and `@& F G` consume two function values and
return a unary function; reference them with `&@.`, `&@,`, `&@&`.
Construction evaluates operands once left to right without invoking
them. Invocation follows the [same combinator order](#composition-and-products).
Use `@ (.field ROW) X` to call a selected function and `@ .field ROW`
to call the selector itself. See [combinators](../examples/tacit/combinators.flx).

### Operatoria: function modifiers

A modifier evaluates its operands once, left to right, without calling
its callback. Apply or compose the resulting curried function normally.
References such as `&@~` permit partial application of the modifier.

| Construction | Invocation |
| --- | --- |
| `@~ F` | Swap two curried arguments: supplying X then Y calls F on Y then X. |
| `@** N F` | Apply F successively N times to one input. F preserves the input type; N is a natural. Zero steps return the original input. Iterations and callback work are metered. |
| `@# K F` | Apply F to rank-K cells of an array, as in `arr.rank K F ARRAY`. |
| `@*: F` | Apply the binary F to the Cartesian pairs of two dense arrays, as in `arr.outer F A B`. |
| `@>[] W F` | Construct a unary sequence function; on input XS, apply `@[] W F XS`. |

A tacit modifier used as a body or branch receives the enclosing
inputs: `back/2 => @~ -`, `offset/1 => @** 3n inc` or
`row_totals/1 => @# 1n row_total`. Tacit counts, ranks and widths are
literals or `@=` captures; ordinary constructors accept computed
operands. Iteration stops at a fatal callback error and does not
force returned actions. Prefer `rollsum => @[] 3n +/` or
`rollsum := &(@[] 3n +/)`; `@>[]` and `&@>[]` still work.

For contextual apply, bind and traversal, see
[contextual calculus](#contextual-calculus). Calls and references must
select a concrete operation or use qualified constructor evidence from
checked input, callback or result types, not runtime overload search.
Unary tacit bodies can omit the source:
`collect/1 : [z] -> ?[z] => @>/ next`. See
[modifiers](../examples/tacit/modifiers.flx).

### Compositio

`@>. G F` constructs a function calling `@>> G (@ F X)` on input
X. Construction evaluates G then F once without invoking them.
Invocation follows the concrete [bind contract](#contextual-calculus).
In a tacit body, G is a unary continuation; F receives the original
inputs. `&@>.` needs a context from its type or supplied functions.

`@// SOURCE` and `&@//` select the collection operation from the
checked contextual item or result type, or use the enclosing signature's
applicative evidence. The input is already evaluated; an unconstrained
empty sequence is ambiguous. Collection retains the source's structure.
With a sequence of sequence choices, it produces Cartesian combinations,
not matrix transposition. See the
[traversal contract](#ordered-structural-traversal).
These compound spellings are canonical-only.

## Named and first-class functions

Named parameters remain useful for pattern matching, substantial local
computation and recursion. `add(x, y: z): z := + x y` consumes two direct
operands. Lambdas use `\x -> EXPR` or `\(x: z, y: z) -> EXPR`. A callable
header is visible throughout its lexical scope, regardless of notation.
Values become visible after their declarations. A callable resolves
these values at its declaration site; a forward call does not initialize
later values or reorder effects. Statically evident premature reads are
rejected; an opaque premature read fails at runtime. A local name or
parameter can shadow a callable.

`&add` obtains a curried function value. Referenceable operators and
selectors include `&+` and `&.reading`; not every special form is
referenceable. `@ F X` supplies one argument even if X is a tuple;
`@@ F ARGS` evaluates F and one tuple (not unit), then supplies its
fields in order. Undersaturation returns a residual function without
running the body. `@: F XS` maps explicitly over a supported collection
or context.

A saturated direct call to a named function with scalar parameter and
result types accepts one collection layer. Primitive types and variables
qualified by `num` or `exact` are scalar for this purpose. For example,
`inc(x: z): z := + x 1` supports both `inc 2` and `inc [2 3]`;
`sq => * . .` likewise accepts a numeric sequence or array. A signature
that takes a collection, has unconstrained type variables, returns an
action or requires further arguments retains ordinary application
semantics; its type is not rewritten. First-class function
values retain their checked signatures: use explicit `@:` or `@:N` for
mapping a function value.

In a lifted call, evaluate all operands once, in written order. At least one
operand is a sequence or a dense array. Sequences align at equal lengths;
dense arrays follow [trailing-axis broadcasting](#elementwise-operations-and-broadcasting).
A scalar operand is reused across the result. Mixing sequences and dense
arrays or nesting collection operands is not admitted. Shape checks happen
before invoking the scalar body. A valid empty result never calls it; dense
rank zero is one cell, not a scalar. Lifted evaluation is strict in index
order (row-major for arrays) and does not add an effect execution boundary.

### Declared arity without named parameters

The declared-arity form `name/M := EXPR` admits any expression whose
checked type supports M curried applications. The header fixes direct
prefix arity independent of the type. For example, `after/1 := @. &sq &inc`
constructs a composed function when called, and `add/1 : q -> q -> q := &+`
returns a residual `q -> q` after one direct operand.

Direct operands run once, left to right, before building the function
from the RHS and applying it. Undersaturating a first-class reference to
the callable does not evaluate the RHS. To construct a function when it
is bound instead, use a value declaration `name := EXPR` and apply it
through `@`. References and tacit operands omit `/M`.
See [functions and inference](../examples/basics/functions.flx).

## Types and inference

Annotations use `:`; omitted types are inferred where context suffices.
An annotation is not a conversion.

| Form | Meaning |
|---|---|
| `n`, `z`, `q`, `d`, `r` | Natural, signed integer, exact rational, exact decimal, approximate real |
| `cx` | Approximate complex number with two finite binary64 components |
| `b`, `c`, `s`, `()` | Boolean, Unicode scalar, string, unit |
| `[a]`, `(a,b)` | Homogeneous sequence and heterogeneous tuple |
| `stream[a]` | Replayable lazy sequence plan with element type `a` |
| `array[a]` | Dense homogeneous array with checked dynamic shape |
| `.{ field:a }`, a declared type name | Structural record and nominal type |
| `#row`, `#(a,b)`, `#.{ field:a }` | Table of nominal, positional or structural rows |
| `{k:v}` | Dictionary keyed by `k`, with values of type `v` |
| `a->b` | Function taking one `a` and returning `b`; arrows associate to the right |
| `?a`, `a^e`, `!a` | Optional, typed result, suspended action |
| `~m[a]` | Application of an abstract unary type constructor to `a` |

Prefix type constructors bind before `^`, which binds before `->`.
`?q^e` means `(?q)^e`; `!q^e` wraps an action, whereas `!(q^e)` is an
action returning a result. `[q^e]` is a sequence of results. Parenthesize
nested results; bare carets cannot chain.

### Schemes, constraints and recursion

A named variable is adjacent `~name`; repeated names within a signature
share a variable. An attached `~m[a]` gives `~m` unary constructor kind;
the argument must be a complete type. A row tail gives a variable row kind.
A name cannot have different kinds within one signature. Use `_` for
ordinary type inference where allowed.
Old apostrophe variables are rejected with a migration diagnostic, without
changing character literals or tilde operators.

Rank-one instantiation freshens quantified variables and constraints.
Variables free in the environment (including captures) are not generalized.
Named functions generalize after checking their dependency group; value
bindings generalize only nonexpansive
expressions: literals, unit, names, references, lambdas, and tuples, sequences,
records or tacit blocks whose constituents or captures are nonexpansive.
An ordinary `@.`, `@,`, or `@&` constructor is nonexpansive only when both
operands are nonexpansive. Other applications, applied constructors,
pipelines, actions and fallible blocks retain shared monotypes and cannot
have universal annotations.

Named signature variables are rigid: checking cannot specialize, equate
distinct variables or let them escape into an enclosing monotype. Lambda
parameter variables are local inference variables; an eligible enclosing
binding can generalize them. See
[inference, annotations and function values](../examples/basics/functions.flx).

Qualifiers such as `| num ~a` constrain explicit signatures. The classes
are `num` (numeric), `exact` (scalar `n`, `z`, `d`, or `q`; implies
`num`), `eq` (semantic equality), `ord` (ordering) and `hash` (hashable
key equality). Functions and actions cannot be compared
structurally. Grouping, joins and dictionaries use the same key equivalence:
hashable primitives (not complex), optional, tuple, structural and nominal
record fields, and sum constructor tags with hashable payloads. Label order
does not affect record equality or hashing. Different nominal identities do
not unify. For parameterized records and sums, only parameters used by a
stored field or alternative must satisfy the class; phantom parameters do not.
Capabilities cover every possible constructor, not just the supplied variant.
Sequences, arrays, tables, dictionaries, results, functions and actions are not
hash keys. No ordering on records or sums is implied.
Qualifiers must cover the operations used by a quantified signature.

Local callables and values are checked in dependency groups. References
inside closures or suspended actions also count as type dependencies.
An acyclic helper can generalize before its callers are checked, even when
written later. Here `both` uses the same forward callable at two types:

```flux
demo(u: ()): (z, s) :=
    both(x: z): (z, s) := (id x, id "flux")
    id(x) := x
    both 1z
```

Bindings in a recursive group are monomorphic while checking that group.
Eligible bindings generalize only afterward, subject to the value restriction
and shared monotypes. A local group can contain both callables and values:
a dependency reached only when a function or action runs does not by itself
create an eager cycle. Eager value cycles and inferred polymorphic recursion
are rejected; separately quantified rigid variables are not implicitly
equated. Dependencies between separate groups do not depend on textual
order. An overload that acts on a shared unresolved type can still need an
annotation, including inside a recursive group or when multiple closures
capture the same unknown type. Type checking does not reorder local
initialization or effects.

### Unary constructor polymorphism

An annotation may quantify over the outer constructor while retaining its
payload type. Kind and constructor bindings are determined during checking,
not by inspecting runtime values.

```flux
keep(x: ~m[~a]): ~m[~a] := x
nested(x: ~m[~m[~a]]): ~m[~m[~a]] := x
maybe : ?z := keep (?1 7z)
items : [z] := keep [2z 5z]
```

Each instantiation picks one head for every occurrence of that constructor
variable. Supported heads are Optional, Sequence, Action, Result with a
fixed error type, the explicit `actres[e,a]` and `actopt[a]` contexts, and
other saturated types with one ordinary nominal parameter. The payload is the
success slot for Result and the second parameter for `actres`; their
error type stays fixed. A multi-parameter nominal type is also eligible
when its owner explicitly designates a payload position (see
[nominal contextual instance declarations](#nominal-contextual-instance-declarations)).

Its lexical declaration, payload slot, and fixed arguments together
identify the constructor. Tuples and arbitrary partial applications are
not eligible. Bare constructor values and arbitrary type-level functions
are not available. Constructor polymorphism alone does not give access to
an operator on an abstract head. In particular,
a wrapper cannot inspect a result or execute a suspension merely because a
concrete instantiation might use that context. An abstract head used to
instantiate another callable must belong to a quantified lexical signature. See [Genus](../examples/tacit/genus.flx).

### Unary constructor parameters on nominal types

In a nominal record or sum header, `~m/1` declares one unary
constructor parameter and `~a` declares an ordinary type parameter.
A field can form the complete type `~m[?~a]`. When applying the nominal
type, a constructor slot takes a bare constructor variable (such as
`~m`) or a native head spelling `!_`, `?_`, or `[_]`. These spellings
denote Action, Optional, and Sequence heads **in a constructor slot only**;
in an ordinary type annotation, the same forms retain their usual
underspecified payload. The value payloads in a nominal application
must still be complete types.

```flux
<< "act"

optional_t[~m/1, ~a] ::
    value : ~m[?~a]

pack(x: ~m[?~a]): optional_t[~m, ~a] := optional_t =>
    value := x

unpack(x: optional_t[~m, ~a]): ~m[?~a] := .value x

pending : optional_t[!_, z] := pack (act.pure (?1 7z))

! =>
    ! print (! (unpack pending))
```

Several declared constructor parameters can be used in a single field,
such as `~f[~g[~a]]`. A head written or inferred in one occurrence
must stay the same in every occurrence of its variable. This is
first-order constructor substitution, not inference of type lambdas
or arbitrary unsaturated constructor applications. Declaring such a
schema does not register it as a contextual instance, infer any
algebraic capability for its wrapped effect, or execute it.

### Checking and elaboration

Lexical identity, structural requirements and numeric domains and lifts
are selected before execution, including for indirect and tacit calls.
Runtime checks cover dynamic shapes, bounds and domain errors, not static
overload choice. User interfaces accept explicit evidence, not arbitrary overload
search. See [typed HIR](implementation.md) for the compiler representation.

Expected types can constrain overloaded calls and their callback operands.
For example, the result of a dense-array map or sum constrains the input
to be dense, not a sequence. A sequence result alone does not distinguish
a sequence map from a map over table rows. When no type requires another
input context, direct mapping still defaults to a sequence. This is
static inference; array dimensions remain dynamic.

A monomorphic partial application of a supported overloaded primitive may
remain unresolved until a later use supplies its missing type. All uses of
that binding must agree. Unsettled overloads are resolved by the existing
defaults where applicable, otherwise they need an annotation. An expansive
binding does not gain a generalized overload, and a consumer cannot
specialize the declared type of a module export. See
[calculated types](../examples/tacit/calculus.flx).

### Explicit interfaces and exact relations

An interface can use a generic nominal record with callable fields. An
optional `method/N : TYPE` field declaration checks that the complete
curried type exposes at least `N` argument domains. The name of the
field remains `method`; project it like any other field.

```flux
mapping[~a, ~b, ~input, ~output] ::
    run/2 : (~a -> ~b) -> ~input -> ~output
transform(w: mapping[~a, ~b, ~input, ~output], f: ~a -> ~b, x: ~input): ~output :=
    @@ (.run w) (f, x)

seqmap: mapping[z, z, [z], [z]] := mapping { run := &@: }
optmap: mapping[z, z, ?z, ?z] := mapping { run := &@: }
```

Each use chooses its witness explicitly. Method implementations are
ordinary checked functions, including functions supplied by a
constrained generic witness constructor. Input and output container
types can be inferred independently from the chosen witness and call.
A witness for a distinct nominal declaration is not interchangeable,
even if its methods have the same types. There is no implicit
instance search, declaration-order priority, higher-kinded witness parameter,
or associated-type projection. Explicitly supplied first-order
parameters represent the associated types.

An `exact` constraint admits a closed operator relation for division:
independent exact inputs can be quantified with the same statically
known rational result. This also works with sequence and dense lifting
when the outer types are known. No dynamic overload lookup is needed.

```flux
ratio/2 : ~a -> ~b -> q | exact ~a, exact ~b => / $1 $2
```

For example, `ratio 1n 4d` yields `1/4`, and `ratio 1r 4d` fails
checking. Unannotated overloads retain their prior defaults.
See [Universalia](../examples/tacit/universalia.flx) for a runnable example.

## Symbolic families and migration

The compiler recognizes a finite operator vocabulary. New canonical
spellings must fit the following semantic families and have a defined
lexical context. Token boundaries, syntactic form and operand count do
not depend on inferred types or on implicit trains of adjacent functions.
This is a design charter, not a grammar for inventing operators. Use
`flux doc NAME` to look up an operator's arity and supported contexts.

| Family | Governing idea | Examples |
| --- | --- | --- |
| `@` | Function application, transformation and contextual composition | `@`, `@@`, `@@N`, `@:`, `@::N`, `@.`, `@,`, `@&`, `@=` |
| `&` | Callable reification or construction of a function value | `&f`, `&+`, `&.field`, `&(BODY)`, `& =>`, `&N: =>` |
| `.` | Identity, projection, access and immutable update | `.`, `.field`, `.1`, `.outer.inner`, `.:`, `.=`, `.@` |
| `+` | Addition and combination | `+`, `+/`, `+:` |
| `-` | Subtraction and arithmetic negation | `-`, `-:` |
| `*` | Multiplication, products and contraction | `*`, `**`, `*.`, `*:`, `*=`, `*/.`, `*/:`, `*/#` |
| `/` | Division or collection contraction | `/`, `//`, `+/`, `@/`, `/:` |
| `\` | Scan and explicit abstraction | `\:`, `\ x -> EXPR` |
| `?` | Choice, absence and selection | `?`, `?=`, `?:`, `??`, `?1` |
| `^` | Typed failure, results and recovery | `^0`, `^1`, `^?`, `^=`, `^:` |
| `!` | Suspended contexts and explicit execution of effects | `!`, `! =>`, `!^ =>`, `!<`, `!>` |
| `#` | Cardinality, shape and tables | `#`, `#.`, `#*`, `#:`, `:#`, `#[` |
| `~` | Boolean negation and attached type variables | `~`, `~a` |
| `:` | Types, definition and conversion | `:`, `::`, `:=`, `:q` |
| `=` | Equality and equivalence classes | `=`, `==`, `=.`, `=:`, `=:/` |
| `<`, `>` | Order, sorting and extremal reductions | `<`, `>=`, `<:`, `>:`, `</`, `>/` |
| `\|` | Alternatives and delimiter-led transformations | `\| =>`, `\|> =>`, `\|>> =>`, `\|:`, `\|\|`; standalone `\|` also denotes absolute value in expression position |
| `$` | Pipeline or tacit positional input | `$`, `$1`, `$2` |
| `;` | Comprehension stage separator | `[PROJECTION ; SOURCE ; POSTPREDICATE]`; not callable. |

Derivative suffixes are design tendencies for registered operators,
not a set of automatic rewrites or parsing rules:

| Suffix | Governing idea | Examples |
| --- | --- | --- |
| `/` | Reduction or contraction | `+/`, `*/`, `>/`, `@/` |
| `:` | Structural or contextual operation | `+:`, `*:`, `@:`, `?:` |
| `.` | Correspondence, projection or canonicalization | `*.`, `@.`, `=.` |
| `=` | Equality-based relation or matching | `*=`, `?=`, `^=` |
| `?` | Conditionality, partiality or failure | `*?`, `^?` |
| `!` | Explicit forcing | `?!` |
| `0`, `1`, `+` | Negative alternative, positive alternative, and positive-alternative test | `?0`, `?1`, `?+`, `^0`, `^1`, `^+` |
| Reduplication | Extended operation within the family | `**`, `@@`, `==` |

See [modifiers](#operatoria-function-modifiers),
[contextual operations](#contextual-calculus) and
[window application](#window-application) for the `@` family.
Repeated composition `@**` derives from power; `@*:` derives from
Cartesian product and is distinct from the explicit fork `@*`.
Lazy sources and collection use the separate
[stream namespace](#lazy-sequences-and-bounded-batches-fluxus).

### Canonical spelling and compatibility

Write compounds as one token; the longest eligible spelling wins.
Separate independent tokens: `* .` versus `*.`, `* *` versus `**`,
`@ &f X` versus product mapping `@&`, `@ .field` versus composition
`@.`, and `@ #`, `@ ~` or `@* *` versus the corresponding compounds.
Where older code used compact `@.field`, `@.1` or `@&f` as two tokens,
write the separating space explicitly.
Migration and formatting preserve meaningful adjacency in `$1`,
`.field`, `~a`, `:q`, `&f`, `f/2` and `-2z`. Tacit capture
`@=` also uses adjacent punctuation, not an ordinary callable token.

Keep `@[]`, `@>[]` and `@][` contiguous. Write `@ [ ... ]` for
ordinary application before a bracketed operand, or `@] [` when a
suffix-window operator precedes an independent bracket. When migrating
pre-0.48 source, separate compact `@[` if it meant application to a
sequence literal, including a literal whose evaluation raises with `^:`.
Write the prefix-window operator and its first operand separately, as
in `@[ &+/ XS`. Compact `@[:` remains `@` then `[:`:
`cut : () -> ([z] -> [z]) => @[: 1n` returns a function taking one
item. An adjacent `]` makes `@[]`: use `[&@[ ]` for a sequence
containing a prefix-window reference, or `[&@[]]` for a full-window reference.

| Compatibility spelling | Canonical spelling or idiom |
| --- | --- |
| `^ BASE N` | `** BASE N` (natural exponent); keep caret in result types and failure forms. |
| `^/ X` | Import `math` and use `math.sqrt X`. |
| `&: A B` | `*. A B` (pairwise product); `*: A B` is Cartesian product. |
| `@>~ F`, `@>^ N F`, `@># K F`, `@>* F` | `@~ F`, `@** N F`, `@# K F`, `@*: F`, respectively. Arity and behavior do not change. |
| `@? F G` in a unary tacit body | `F . G` for a known binary head; otherwise use an explicit fork with the identity branch. |
| `@* F G H` in a tacit body | `F G H` when F is a known binary head and the branch grouping is preserved; otherwise use the general fork. |
| `@. F G` inside a tacit body | `F G` when F is a known unary head and the branch grouping is preserved. Keep ordinary first-class `@.`. |
| Unqualified `take`, `drop`, `slice`, `flat`, `tr` | `[:`, `:]`, `sect`, `,.`, `\|:`, respectively. |

`sect` retains its arity; `rev`, `form` and `dim` remain available.
The old modifier spellings and the tacit hook `@?` are not canonical.
Rewriting tacit `@*` or `@.` is optional: both remain valid
in canonical source. Respect shadowing, capture timing and evaluation order.
Keep explicit `@ =>` forks for computed combiners.

Use the [migration guide](migration.md) when older compact tokens would
otherwise fuse under today's grammar.

### Constantia source migration

The [0.45 converter](migration.md#intermediate-conversion-targets) reads 0.41
source. Review compact `# .field X` and `*/ .field X` boundaries:
the separating space distinguishes a selector from `#.` and `*/.`.
The attached table type `#.{ field : z }` and named array operations
remain canonical.

Help distinguishes operations, function constructors and grammatical
forms (for example, `flux doc '$'`). `;` separates comprehension stages.
`@>` is retired and `~=` is recognized but unimplemented. Use `rev` for
reversal, not `~:`.

## Exact and approximate numerics

Unsuffixed integers take a numeric context or default to `z`; unsuffixed
fractions default to exact `q`. A suffix fixes the domain; scientific
notation requires `r`. Naturals are nonnegative, rationals are reduced
with positive denominators, and exact integers and rationals are not
machine-width bounded. Decimal preserves written scale (`1.20d`: coefficient
120 at scale 2), without a distinct negative zero. Reals are finite IEEE
754 binary64 values.

- Exact promotion widens `n` to `z` to `d` to `q`, never implicitly to `r`.
  An integer enters `d` at scale zero. Decimal sums and differences keep
  the greater scale; products add scales; a natural power multiplies
  scale by its exponent; negation and absolute value keep scale.
- Exact `/` returns `q`; real `/` takes two reals. Integral `//` floors
  and `% a b` equals `a - b * floor(a/b)`; a nonzero remainder takes b's
  sign. `** X N` preserves the base domain, takes a natural exponent and gives
  its multiplicative identity for exponent zero.
- Natural subtraction underflow, ordinary division by zero and nonfinite
  results are fatal diagnostics. `math.div` instead yields
  `q^numerr` (`divzero` or `range`).
- `:n` and `:z` need an integral value, and `:n` needs nonnegativity.
  `:d` needs a finite exact decimal expansion. `math.quantize SCALE VALUE`
  returns a `d` at natural SCALE, rounding exact VALUE to nearest with
  ties to even.
- On a real, `:q` recovers the stored binary64 fraction, including
  subnormals; `:d` converts that fraction rather than its shortest printed
  decimal. `:r` rounds exact values directly to binary64 nearest with
  ties to even; overflow is diagnosed, not infinity. `:cx` converts the
  same real and exact domains explicitly to complex, using the same
  rounding and overflow rules for the real component and a positive
  zero imaginary component. A complex input keeps both components
  unchanged, including the sign of any zero.

Numeric equality and hash keys ignore decimal scale and the sign of real
zero. Pointwise operations on sequences preserve shape, broadcasting a
scalar or taking two equal-length sequences. `==` compares whole compatible
values without lifting. Resource bounds (e.g. exact bits and decimal scale)
are diagnosed instead of wrapping or rounding.

See [wide arithmetic](../examples/mathematics/exact.flx),
[rational calculations](../examples/mathematics/rational.flx),
[rounding](../examples/mathematics/rounding.flx) and
[approximation](../examples/mathematics/approximation.flx).

## Algebraic types and matching

An indented sequence of variants after `::` declares a distinct nominal sum.
Constructors consume one operand per payload type; a nullary constructor
is a value. Export the sum name to expose its constructors as qualified
members. Type parameters and applications use adjacent brackets:

```flux
tree[~a] ::
    | leaf ~a
    | node tree[~a] tree[~a]
```

Multiple type arguments are comma-separated; `tree[z]` and `tree[s]`
are distinct applications. Each constructor use infers parameters from its
payloads and their constraints; phantom parameters may need context.
Nominal records take the same ordinary type parameters. For example:

```flux
box[~a] ::
    item : ~a
wrap(x:~a):box[~a] := box { item := x }
rows:#box[z] := #[]
```

Each construction infers fresh arguments from its fields and expected type;
annotate a phantom parameter that neither determines. A projection substitutes
the actual arguments, so `.item` on `box[z]` yields `z` and on `box[s]`
yields `s`. The declaration fixes field order and nominal identity even in
an empty table or across a module boundary. Unrelated records are never
interchangeable merely because their fields coincide. Nominal parameters
range over complete types; GADTs are unavailable.

A module-root type alias uses `::=` instead of the nominal declaration `::`.
It is an abbreviation in type annotations only: it does not introduce a
constructor, representation, contextual instance, or numeric conversion.

```flux
reconerr ::
    | rejected s
money ::= d
matrix[~a] ::= [|~a]
outcome[~a] ::= !<~a^reconerr>
```

Supply all arguments to a parameterized alias in adjacent brackets.
Aliases can refer to later aliases in the same module, but cycles and
overly large expansions are rejected, even for unused declarations.
Parameters are ordinary type variables, not shape, row, effect-row or
constructor variables. Each parameter must occur in the alias body; unlike
nominal types, aliases cannot have phantom parameters. A fixed dense shape
may be abbreviated.

An alias is private to its declaring source module. An exported function
may use aliases in its authored signature; the checked interface exposes
the expanded types. Importing an alias directly and declaring an alias
inside a local block are not supported.

`?= VALUE =>` evaluates VALUE once, then runs the first matching indented
`PATTERN : BODY` arm with fresh immutable bindings. The arms must accept VALUE's
type and share an output type. Incomplete matches and unreachable arms
are rejected, including on nested finite alternatives.

Patterns: `_`, unqualified binders, visible fixed-arity constructors,
tuples `(P, Q)`, record fields `.{ field := P }`, optionals `?0`/`?1 P`,
Booleans `0b`/`1b`, unit `()`, and sequences. A record pattern may omit
fields. Constructor names take priority over ordinary binders; repeated
fields or binders in one arm are invalid.

A callable can use the same patterns directly as layout clauses:

```flux
measure : ?z -> z =>
    ?0 : 0z
    (?1 item) : item
```

An unnumbered clausal declaration is unary. Use `name/N` for `N`
independent patterns on each clause header, and use a tuple pattern
to match one tuple argument. Each clause header ends in `:` followed
by an ordinary expression or an indented block. Clauses share one
recursive callable name. Operands are evaluated once before matching;
the first matching clause wins, and the ordinary exhaustiveness,
unreachable-arm and duplicate-binder checks apply. An initial line
that could be a numeric conversion is not a clause opener; spell a
bare conversion-name body inside parentheses in that position.

`[]` matches only the empty sequence; `[P Q]` matches exactly two elements.
`[P Q | tail]` matches the first two elements and binds the remaining
sequence, which may be empty. The rest is an explicit name binder or `_`,
and requires a nonempty prefix. These patterns do not match dense arrays
or tables. At most 64 prefix patterns are allowed; nested coverage checks
are also bounded. Ranges and arbitrary scalar constants are unavailable.
See [recursive trees](../examples/basics/trees.flx).

## Collections, records and tables

Sequences preserve order and duplicates; tuples may mix types. A structural
record infers its fields; a nominal record has a declared schema and a
distinct type. Use a line-ending `. =>` for structural construction or
`row =>` for a lexically resolved nominal record constructor:

```flux
row ::
    name : s
    count : z
item := row =>
    name := "a"
    count := 3z
summary := . =>
    label := .name item
    doubled := * 2z (.count item)
```

Fields align at the body margin. A deeper expression supplies a field's
value; a dedent ends the record. These bodies can also appear inside a tuple,
sequence, or table literal. Fields are values, not local bindings. Nested
and qualified nominal constructors use the same lexical lookup as the
equivalent braced form. If an older prefix application used `.` as one
operand followed by a pure block, group the identity as `(.)` before
`=>` so that it is not read as a record opener.

For compact data, use commas: `.{ a := 1z, b := 2z }`,
`row { name := "a", count := 3z }`, and `row :: { name:s, count:z }`.
The same separators apply to record types and patterns. A final separator
is optional; semicolon-separated fields are not canonical.
Project fields with `.field` and tuple positions
with one-based selectors such as `.1`. A table projection yields a column
sequence; projection can infer an open field requirement.

An attached projection path such as `.latest.value` or `.endpoints.1.x`
is one unary selector. Its segments apply from left to right: `.latest.value x`
means `.value (.latest x)`; `&.latest.value` is its first-class function.
Ordinary checked projection rules apply at every segment, without implicit
unwrapping of optional or result values. Whitespace separates two independent
prefix selectors, as in `.value .latest x`. Write that space when
migrating older source that treated adjacent selectors independently.

An attached projection bundle shares one root without constructing a table:
`.[.a .nested.b] root` yields a tuple, while
`.[first := .a, second := .nested.b] root` yields an ordered structural
record. Tuple bundles take two or more paths separated by spaces or commas.
Named bundles use comma-separated, unique output labels. Both admit up to
24 paths. The root is evaluated once before the paths, which use ordinary
checked projection in written order. A bundle does not traverse an optional
or a result. `&.[.a .b]` reifies a unary bundle; a registered callback
position accepts the same form without `&`. A bare bundle in a unary tacit
body consumes that input. Whitespace between `.` and `[` keeps the ordinary
identity and sequence forms separate; only a complete attached selector
list takes the new meaning.

Use `.= PATH VALUE ROOT` to replace a field or `.@ PATH F ROOT` to
transform it. These forms require an authored path of named, total record
fields. They preserve the root's checked type, field order and unchanged
siblings; the callback receives the old field value once, and its returned
value must have the same field type. They do not mutate, unwrap a context
or execute an action. First-class lenses remain available for dynamically
chosen paths. In a unary tacit body the root may be omitted.

Bundle independent edits with `.={status := "closed", customer.active := 0b} row`
or `.@{customer.name := normalize, amount := (* . 2z)} row`. Mix
replacement and transformation in a single replacement bundle with
`.={status := "closed", customer.name => normalize} row`: `:=` replaces
and `=>` transforms. The original `.@{` continues to use `:=` for
transformations. Each key is a bare, attached path of named fields. Duplicate paths and paths that contain
another edit path are rejected, in either order. Sibling paths are allowed.
An edit bundle contains one to twelve entries. Evaluate edit operands once
in source order, then evaluate the root once, then perform edits in source
order. Transformations receive the old value of their selected field.
These are the same checked immutable field operations as `.=` and `.@`;
there is no implicit forcing, unwrapping, or mutation.

In an ordinary anonymous structural record, `.{ .. prefix, total := 3z,
.. suffix }` expands records in written order without overwriting. Each
operand is evaluated once. Expansion uses the same checked disjoint row
merge as `rec.merge`, including its restriction on extending an open
left-hand row. A duplicate label is an error whether explicit or supplied
by a spread. A record admits up to twelve spread operands. Nominal
constructors and tacit record products do not admit spread entries.

A field name alone, `.{site, slot}`, uses the corresponding lexical value
and keeps the authored field order. A structural record in a tacit body may
use attached projection puns, `.{.site, .slot, millimetres := .level}`.
A projection pun takes its output label from the last named segment.
A name appearing twice after pun expansion is a duplicate field error.
Tuple and record members in a tacit product share the enclosing input:
`describe => (#, +/)` returns a count and sum, whereas
`describe => .{count := #, total := +/, operation := &+/}`
also stores the summation function without applying it. A written `&`
at the start of a product member supplies a first-class function value.
Ordinary overload rules still apply; for example, a signature may need
to distinguish the source of a cardinality from a sequence, array, or table.

A written nested selection, `select => .{customer.{id, name}, amount, date}`,
takes its field names from the unary input, not from lexical variables.
It reconstructs a structural record, keeping the selected fields in their
written order and nesting the customer subrecord under `customer`. This
form uses bare field names and one or more attached nested groups. It
does not implicitly enter an Optional or Result field.

A table is an ordered collection of same-type record or tuple rows.
`#[...]` builds a table; `#:` takes a row sequence or nonempty record of
equal-length columns; `:#` extracts rows. Ambiguous empty values need
type context. Schemas (including field order for interchange) survive
empty results, and zero-field tables retain their row count. Physical
storage is not part of the schema contract.

`?:` filters sequences or tables by predicate or equal-length Boolean
mask, preserving order. `+:` concatenates compatible collections without
deduplication. `*.` zips equal-length sequences; `*:` forms their Cartesian
product. `.:` looks up a one-based sequence/table index or dictionary key,
returning absence if invalid or missing. A dictionary literal uses
`#{ key : value, key : value }` (optional final comma); grouping (`=:`)
also produces dictionaries. Keys have one checked `hash` type and values one
common type. `#{}` needs a key and value type from context, for example
`empty:{s:z} := #{}`. Each key is evaluated once, then its value, in insertion
order. A duplicate by Flux key equivalence (including equal decimal values
with different scales) is a fatal error at the duplicate key **before** its
value is evaluated. Rendering and mapping preserve insertion order.

Sequence and table sorts (including deferred query sorts when run) and
sequence grading evaluate a key once per input item in source order.
They agree on ascending order, and descending order also preserves the
relative input order of equal keys. A failed comparison is a fatal
diagnostic, never equality. The runtime charges the logical comparison
allowance before sorting, tracks permutation storage, and checks
cancellation periodically during native ordering. One scalar native
comparison is not itself interrupted by cancellation.

### Attached relational keys

An attached nonempty list of selectors supplies a key without a written
callback: `>:[.date] ROWS` and `<:[.date] ROWS` sort in ascending and
descending order, `=:[.id] ROWS` groups, and `=.[.id] ROWS` retains
the first row for each key. Distinct by key preserves sequence or table
layout and source order. Its keys obey Flux hash equality. Use a
space or comma to separate several selectors. Group, distinct and join
then use a tuple key in written order. Sorting, for example
`>:[.date .id] ROWS`, uses stable passes from the last selector to the
first. This orders keys lexicographically without adding a tuple
ordering relation. A checked compact scalar projection chain over a ready
columnar table may construct one equivalent stable permutation instead.
It preserves the logical work allowance of every pass; computed selectors
and cases that cannot meet the ordered reference admission retain the
ordinary execution. A retained index view shares its backing storage and
may use less tracked memory than materialized rows.
Attached selectors may be paths, but not arbitrary expressions. A
separated bracket remains an ordinary operand. Existing unqualified
whole-value distinct and unqualified collection operations are unchanged.

The forms `*=[.id] LEFT RIGHT` and `*?[.id] LEFT RIGHT` select the
same-key inner and left equijoin. They preserve the same ordering,
duplicate combinations, and missing values as the existing same-key
forms. A composite selector key can be checked against both schemas
independently. Two-key joins retain their separate callbacks.

In a unary tacit body the source may be implicit for sort, group, and keyed
distinct: `unique => =.[.id]` is equivalent to `unique => =.[.id] .`.
A keyed join with one written table uses that table on the right.
For whole-value distinct over a singleton projection branch, separate the
bracket: `=. [.id]`. Use versioned migration to make this distinction
explicit in 0.85–0.86 source. For computed keys,
the expanded sort, group, joined callback forms, and
`df.distinctby KEY ROWS` remain available.

### Shared-key joins and grouped summaries

`*=: KEY LEFT RIGHT` and `*?: KEY LEFT RIGHT` are the shared-key
forms of inner and left equijoins. A computed key expression is evaluated
once before the two table operands. Capture-free authored selectors and
selector tuples can be instantiated independently against the two row
schemas when their checked key type is common. These joins
preserve the corresponding two-key operation's ordering, duplicate
combinations, equality and unmatched-row rules. With only one table written
in a unary tacit body, the enclosing input is the left table and the written
table is the right. A grouped unary tacit
tuple, such as `(.account, .period)`, can select a compound key.

An attached result projection produces a table with the authored record
fields, for example:

```flux
ledger := #[.{id := 1z, due := 10z, paid := 7z}]
accounts := #[.{id := 1z, name := "example"}]
variances := *=[.id]{id := .1.id, name := .2.name, variance := - .1.due .1.paid} ledger accounts
```

The brace must immediately follow the shared key qualifier. If the first
field is a projection pun, separate it from the brace as in `{ .2.name}`.
Each field is a unary tacit term over the joined pair. The entire join, including its
admission checks, completes before the projection is constructed. Projection
visits completed joins in their existing order and retains the checked schema
on empty results. No join/projection fusion is implied. With `*?[.id]{...}`,
`.2` remains an Optional row; use an explicit contextual map (for example
`name := @: .name .2`) rather than treating a missing match as a record.

`*?+[.id] LEFT RIGHT` and `*?0[.id] LEFT RIGHT` are shared-key semi and
anti joins respectively. They retain left rows with or without a match and
never duplicate a row for multiple right matches. They use the same stable
order and optional-key equality as `df.semi` and `df.anti`. The bracket is
required for these spellings; use the named operations for computed keys.

`=:/ KEY SUMMARY TABLE` groups a table by the unary key callback and
invokes the unary summary callback once per group. The callback receives
a table with the original checked layout and the group's rows in source
order. The result is a table with two fields, `key` and `summary`, in that
order. Keys follow their first occurrence; all keys are evaluated before
any group is summarized. Empty input invokes neither callback and
retains the checked result layout. A summary can be scalar or structured;
it is neither unwrapped nor executed if it returns a contextual value.
For example, `=:/ .city (+/ .amount) rows` yields one sum per city.

For flat checked summaries, write
`=:/[.city]{total := +/ .amount, count := #} rows`. Both the key
brackets and the summary braces are attached. Each named summary is a
unary tacit expression over its group table. With multiple selectors, the
compound key retains selector order; each output key field takes its final
named path segment as its label. Key fields appear before summaries, in
written order. Duplicate key labels, duplicate summaries and collisions
between the two are rejected. A unary tacit declaration can omit the source.

The attached form lowers to the existing flat grouped aggregation, not a
map over the nested result of `=:/ KEY SUMMARY TABLE`. All keys are
evaluated before summaries, groups appear in first-occurrence order, and
summaries run in written field order over original row order. Checked
schemas exist even for empty inputs. Summaries do not implicitly unwrap
or execute their results; ordinary tacit captures are constructed once.

### Counted sequence products

`*.N S1 … SN` forms aligned tuples from strict, equal-length sequences.
`*:N S1 … SN` forms their Cartesian product in source order, with the
rightmost source varying fastest. Each result is a flat N-field tuple;
elements from different sources may have different types.

```flux
aligned := *.3 [1z 2z] ["a" "b"] [1b 0b]
crossed := *:3 [1z 2z] ["a" "b"] [1b]
zip_three => *.3
cartesian_three := &*:3
```

The attached unsuffixed width is 2–64 and fixes operand count before
checking. Source expressions evaluate once, left to right. An unequal
aligned length is a diagnostic, never silent truncation. An empty Cartesian
operand makes the result empty after all source expressions have evaluated.
The Cartesian cardinality is checked against runtime limits before result
allocation. These forms do not change the binary operators or introduce
dense or lazy product semantics.

### Sequence comprehensions

`[PROJECTION ; SOURCE]` constructs a sequence. An authored semicolon at
the immediate bracket depth distinguishes the form from an ordinary
sequence literal. Use commas after the source for predicates on the
original item, and a second semicolon for predicates on the projected
item. There can be several predicates in either stage, separated by
commas. Predicates must return `b`; the result preserves input order and
duplicates. The source is evaluated once, before constructing any
projection or predicate. Each prefilter runs on the whole surviving
sequence before the next prefilter or projection is constructed; each
postfilter likewise runs after projection or the preceding postfilter.
This staging also applies to computed captures. Neither a nested bracket's stage separators nor punctuation
inside a literal or comment belongs to the containing bracket.

Projection and each predicate are unary tacit bodies. The source is an
ordinary sequence expression in the enclosing lexical scope. For
example, the source of an inner comprehension can use the enclosing
item, but the inner projection receives an item of that source. Nothing
in a comprehension unwraps a contextual value or executes an action
implicitly. A reduction such as `+/` is applied to the resulting sequence
as an ordinary expression.

```flux
xs := [-5z 2z 4z 12z]
before := [* . . ; xs, > . 10z]
after := [* . . ; xs ; > . 10z]
nested := [[* . . ; .] ; [[2z 3z] [4z]]]
sum_large := +/ [* . . ; .. 1z 100z ; > . 100z]
```

Here `before` is `[144]`, `after` is `[25 16 144]`, and `nested`
is `[[4 9] [16]]`. See the runnable
[comprehension example](../examples/basics/comprehensions.flx).

A named comprehension begins its source stage with `name: SOURCE`.
Each subsequent comma-separated qualifier can be another generator, a
local binding `name := EXPR`, or an ordinary Boolean expression.
A generator source or local value sees only the enclosing scope and the
bindings that precede it. The projection sees all bindings. Traverse
left to right, with the rightmost generator varying fastest. A predicate
skips later qualifiers and the projection for a rejected row. A local
binding is evaluated once per reaching row. Named bindings do not escape;
postfilters are unary tacit bodies over the finished projection, not over
its generator bindings.

```flux
xs := [1z 2z 3z]
pairs := [
    (x, y, total)
    ; x: xs,
      y: .. 1z x,
      total := + x y,
      > total 2z
]
filtered := [(x, y) ; x: xs, y: xs, < x y ; < .2 3z]
```

The first result is `[(2, 1, 3) (2, 2, 4) (3, 1, 4) (3, 2, 5) (3, 3, 6)]`;
the second is `[(1, 2)]`. See the runnable
[named comprehension example](../examples/basics/comprehensions-named.flx).

### Dense comprehensions

`[| PROJECTION ; ARRAY]` maps each element of an existing dense array,
preserving its full shape and row-major order. It does not implicitly
convert a sequence into an array. Use a named generator to construct a
rank-one array from a sequence.

```flux
grid := [|+ (* x 10z) y ; x: [1z 2z], y: [3z 4z 5z]]
twice := [|* . 2z ; grid]
```

Named dense generators produce one axis per independent strict sequence,
in the written order, up to the dense rank limit. Sources are evaluated
once from left to right, outside the generator bindings. The projection
sees all bindings; the last axis varies fastest. An empty source retains
its zero extent and the projection does not run. A projected collection
is one cell, not a new axis. Filters, guards, dependent generator
sources, and local qualifier bindings are not admitted.

### Stream comprehensions

In canonical source, `stream[PROJECTION ; SOURCE]` constructs a
replayable stream plan. The name and bracket must be attached, and a
lexical binding named `stream` keeps its ordinary meaning. Sources are
streams, not implicitly converted sequences; use `stream.from` when
the source is a strict sequence.

The first source expression is evaluated when constructing the plan.
Projections, guards, and later dependent generators are applied only
as downstream demand reaches them. Named bindings have the same scope
as in sequence comprehensions. Commas introduce preselection or named
qualifiers; a second semicolon introduces predicates on projected
values. Enumeration is depth-first, with the rightmost generator
varying fastest. An infinite inner stream can prevent visiting later
outer elements; there is no implicit fair interleaving. A bounded
consumer need not visit the whole source. Pulling a plan again starts
a fresh cursor. No stream comprehension executes an action implicitly.

```flux
<< "stream"
pairs := stream[(x, y) ; x: stream.range 1n 3n, y: stream.range 1n x]
first := stream.collect (stream.take 3n pairs)
```

Here `first` is `[(1, 1) (2, 1) (2, 2)]`. Strict comprehensions
retain their own materialization and evaluation barriers.

### Ordered dictionary entry sources

In an eager named sequence, table or dictionary comprehension, a two-slot
pattern can enumerate a dictionary as `(KEY, VALUE): DICTIONARY`. Entries
keep insertion order, and each tuple is passed to the same checked generator
callback as a sequence item. The complete source stage is formed before
the dependent projection. This is not an implicit conversion of streams,
contextual values or dense axes.

### Table and dictionary comprehensions

`#[ROW ; SOURCE, ... ; POSTPREDICATE]` uses the same qualifier and
postselection stages as the sequence form. The projected type must
be a record or tuple, even when the result is empty. The result is a
table with the checked row schema; the predicates see source items
before projection and projected rows afterward. A table comprehension
can take a sequence or a table as its source, including for a named
generator. Table rows are visited in their stored order. Sequence and
dictionary comprehensions require sequence sources.

`#{KEY : VALUE ; SOURCE, ...}` projects a key and a value separately.
In the implicit form these are independent unary tacit bodies; in the
named form they are ordinary expressions that see the generator bindings.
Keys must satisfy `hash`, and the dictionary preserves insertion order.
Keys are evaluated and checked for duplicates before their corresponding
values are evaluated, as in dictionary literals. Dictionary comprehensions
admit preselection, but not a second semicolon: filter the source before
constructing the dictionary. Ordinary dictionary literals use commas
between entries.

```flux
xs := [1z 2z 3z]
squares := #[(., * . .) ; xs, > . 1z ; < .2 10z]
selected := #[(.2, .1) ; squares, > .2 4z]
lookup := #{ x : y ; x: xs, y := * x x, > y 1z }
```

See the runnable
[collection comprehension example](../examples/basics/comprehensions-collections.flx).

### Open structural rows

`.{ value:q, | ~r }` requires a rational `value` and permits other fields.
`#.{ value:q, | ~r }` is the table form. Repeated tails share their remaining
fields; distinct tails are independent. A variable cannot have both type
and row kinds in one signature. Missing or conflicting fields are static
errors.

Returning the same tail preserves extra columns. Extending it (e.g.
`#.{ value:q, squared:q, | ~r }`) requires the new field to be absent.
Checked interfaces preserve this evidence even for empty tables.
Nominal rows do not implicitly satisfy structural annotations.
`df.structural T` views named fields structurally without changing
names, order, types or values, and is identity on already structural
named-field tables. `#:` column records and `df.extend` require a closed
schema of sequences; reconstruction from rows can preserve an open tail.
See [open rows](../examples/tables/open-rows.flx).

### Immutable field access

Import `rec` for transformations over named fields:

| Operation | Contract |
| --- | --- |
| `rec.merge LEFT RIGHT` | Returns a structural record with all fields of `LEFT` followed by those of `RIGHT`. Field sets must be disjoint. The right row may be open; its scheme retains field exclusions. An open left row is admitted only with an empty closed right row: Flux row types cannot express an unknown prefix followed by known fields. |
| `rec.drop &.field ROW` | Removes a known field from a structural record, preserving the remaining fields and row tail. |
| `rec.path &.field` | Constructs an opaque `lens[S,A]` for a field of type `A` on a structural or nominal record `S`. The selector must be authored, not computed. |
| `rec.then OUTER INNER` | Composes paths in access order: follow `OUTER` first, then `INNER`. |
| `rec.get P ROW`; `rec.set P VALUE ROW` | Reads or immutably replaces the focus. Replacement must have the same checked type. |
| `rec.over P F ROW` | Applies `F:A->A` once to the focus and returns the updated root, retaining its type and all other fields. |
| `rec.preview P OPT`; `rec.over_some P F OPT` | Reads or updates through an optional root. Absence remains absent without invoking `F`; nested optionals remain distinct. |

`rec.path` and `rec.drop` take the named projection syntax directly and
are not first-class callables. Other operations accept first-class lenses
and callbacks; callback results that are actions remain suspended. Neither
merging nor dropping silently converts nominal records to structural ones.
See [correcting a nested reading](../examples/basics/record-paths.flx).

### Sequence operators and reductions

`# X` counts items, Unicode scalars in strings or rows in tables.
`.. LOW HIGH` is inclusive, ascending and integral; LOW > HIGH is empty.
`[: N X` takes a prefix and `:] N X` drops it, clamping N to the length.
`sect START COUNT X` takes up to COUNT items from one-based START;
zero is invalid and a positive out-of-range start gives empty. These and
`rev X` preserve sequence, table or string kind. String positions count
Unicode scalars. `,. XSS` flattens one sequence level; `|: XSS` transposes
equal-length rows and rejects ragged sequences. `>: KEY X` and `<: KEY X`
sort ascending and descending, respectively, preserving ties' input order.

Sequence reductions require sequences (project table columns first).
[Dense forms](#reduction-scan-and-contraction) reduce an axis.
Numeric `+/ X`, `*/ X` and Boolean `&&/ X`, `||/ X` have empty identities
zero, one, true and false, respectively. Numeric reductions use the checked domain.
`+ A B` also concatenates two scalar strings, and `+/ XS` concatenates
a sequence of strings in order. The empty `[s]` reduces to `""`. These
overloads do not coerce other values or add pointwise string lifting.
Without a string operand or result type, numeric inference still applies.
Text concatenation preserves all scalars without normalization. Output
is subject to the 8 MiB text-operation limit, work budget and tracked
memory admission.

```flux
greeting := + "hello" " world"
letters := +/ ["a" "b" "c"]
nothing : s := +/ []
```
`>/ X` and `</ X` return optional numeric extrema, absent on empty input.
`/: F SEED XS` folds from SEED; `\: F SEED XS` scans including SEED.
A seeded fold also admits an optional or Result source. It invokes
`F SEED PAYLOAD` once for presence or success and yields SEED unchanged
for absence or failure. All three operands are evaluated strictly;
skipping a callback invocation does not skip constructing the callback.
This folds over the success structure; it is not Result recovery and does
not visit its error payload. Scans retain their sequence and array
contracts.

`@/ F XS` takes a curried `a->a->a` and `[a]`, evaluates both operands
once in order, then folds left from the first element, calling F once
per remaining element. It returns `?a`: empty and singleton cases are
`?0` and `?1 X`, without callback calls. Elements that are optionals,
results or actions are not unwrapped, propagated or executed.
`@/ &- [10 3 2]` gives `?1 5`. See [sequence calculus](../examples/basics/sequence-calculus.flx).

Lexical distinctions: `|: q` transposes q, whereas `|:q x` is absolute
value of a conversion. Write `@ /` to keep application and division
separate from `@/`. Tuple separators can adjoin selectors.
`take`, `drop`, `slice`, `flat`, `tr` alias `[:`, `:]`, `sect`, `,.`, `|:`;
the formatter does not rewrite aliases.

Use the [Statistica](#statistics-probability-and-inference-statistica) operations
for new statistical code. Existing prelude statistics retain their
[compatibility contracts](#statistical-compatibility-operations).
See [percentiles](../examples/statistics/percentiles.flx) and
[descriptive statistics](../examples/statistics/descriptive.flx).

## Dense arrays and indexed sequences

An `array[a]` has homogeneous elements and checked dynamic shape; the
reserved constructor `array` takes one type argument. Arrays use logical
row-major order (last coordinate fastest). Ragged nested sequences are
distinct and never implicitly flattened into arrays. Rank-zero shape
`[]` has one element; a zero dimension makes an empty array without
dropping dimensions.

### Construction and indexing

| Operation | Contract |
| --- | --- |
| `#* SHAPE ITEMS` | Equivalent to `form`. Shape has type `[n]`. Consume a sequence or ravel an array in row-major order. The element count must equal the product of the dimensions; no cycling, truncation or padding. |
| `#*[DIMS] ITEMS` | Attached literal dimensions. Uses the same checked construction; zero dimensions and rank zero (`#*[]`) are allowed. Separate `#*` from its shape operand to compute dimensions at runtime. |
| `#. A`, `# A`, `,. A` | Inspect dimensions as `[n]`, count elements as `n`, or ravel to `[a]`, respectively. `dim` and `arr.shape` are equivalent to `#.`. |
| `.: COORDS A` | Return `?a` at one-based natural coordinates. Wrong coordinate count, zero or an out-of-range coordinate gives absence. For rank zero use `[]`. |
| `.:#[COORDS] A`, `arr.get COORDS A` | Return `a` when source checking proves every one-based coordinate in bounds and the coordinate count equals the known rank. Unknown bounds or coordinates are rejected. For rank zero use `[]`. |
| `@: F A` | Map a checked unary function over elements in row-major order, preserving shape. |
| `\|: A` | Reverse the order of the axes. Rank-zero and rank-one arrays are unchanged. |
| `arr.axes PERM A` | Rearrange axes in the given order, using a full, one-based permutation. |
| `arr.sect STARTS COUNTS A` | Take a rectangular section. Both vectors of naturals must match the rank. Starts are one-based; zero is invalid and an out-of-range start gives zero width on that axis. Counts clamp to the available length; zero counts give zero width. No axes are removed. |

Unqualified forms need no import. Import `arr` for `arr.reshape`
(sequence input only), `arr.shape`, `arr.ravel`, `arr.at`, `arr.map` and
other qualified calls. An ambiguous `&#*` or `&form` needs a checked
sequence or array input type. The canonical lexer recognizes `#.` and `#*`
as indivisible tokens: separate distinct operators and selectors, for example
`# .values R` and `# * A B`. The attached table type `#.{ field:a }` keeps
its existing meaning. Shared operators keep their
[sequence semantics](#sequence-operators-and-reductions) on sequences.

The attached form `.:#[1 2] A` needs no import. It accepts only natural
coordinate literals and never falls back to optional lookup. Whitespace
separates the tokens: `.: [1n 2n] A` is an ordinary optional lookup,
`.:[1] INDICES A` still gathers along an axis.
A standalone `#[` opens a table, not a coordinate vector.

`arr.get` uses the existing shape facts from dense construction, supported
array operations, and fixed-shape named parameters. Coordinates must be a
known literal vector or a binding with the same established vector; computed
coordinates and symbolic or erased bounds do not establish access in this
initial form. Ordinary `.:` and `arr.at` retain their optional results for
dynamic lookup. Raw `&arr.get` is rejected because its rank-independent
function type cannot retain the proof. A shaped wrapper can be passed,
partially applied, or composed normally:

```flux
<< arr
first(a: [|z | 2]): z := .:#[1] a
getter := &first
```

Each saturated wrapper invocation retains its runtime shape guard, including
calls whose input shape was erased. Access also retains defensive runtime
coordinate checks and observes logical array order through strided views.

A rectangular literal starts with `[|`. Its leaf cells are evaluated in
row-major order, using the same checked element and allocation semantics as
`#*`. Nested bracket rows must all have the same shape; ragged rows or a
mixture of rows and cells at one depth are errors. Parenthesize a
sequence-valued cell to distinguish it from a row. An empty literal denotes a
length-zero vector; nested empty rows preserve their explicit zero extent.
Use `#*` for a rank-zero value, a computed shape, or dimensions that cannot be
conveyed by written rows.

```flux
v : [|z | 3] := [|1z 2z 3z]
m : [|z | 2 3] := [|
    [1z 2z 3z]
    [4z 5z 6z]
]
scalar : [|z |] := #*[] [7z]
```

The type `[|a]` is equivalent to `array[a]`. An explicit shape section
`[|a | DIMS]` uses the same refinements as `array[a | DIMS]`, including
an empty section for rank zero. Ordinary `[a]` remains a sequence type.

### Optional shape refinements

A named or tacit callable parameter, callable result, or immutable value may
annotate a dense-array shape as `array[a | DIMS]`. The refinement may
also appear inside Optional and either payload of Result. For example,
`array[r | 3 4]` has rank two and `array[r |]` has rank zero. Dimensions
are unsuffixed natural constants, independent wildcards `_`, or
signature-local variables such as `~m`. Repeating a variable requires equal
dimensions; each result variable must have appeared in an input of that
declaration. Shape variables do not bind ordinary type variables of the same
spelling. The maximum rank is 16, and a callable may use up to 64 distinct
dimension variables. Unrefined `array[a]` remains fully dynamic.

```flux
<< "arr"
matmul/2 : array[z | ~m ~k] -> array[z | ~k ~n] -> array[z | ~m ~n] =>
    arr.mul $1 $2
a := form [2 3] [1z 2z 3z 4z 5z 6z]
b := form [3 2] [7z 8z 9z 10z 11z 12z]
product : array[z | 2 2] := matmul a b
```

A provable mismatch at a direct call is a compile error. For an unknown shape,
the callable checks its input contract after all supplied operands have been
evaluated and before its body runs. The same check applies to references,
curried/tuple applications, and exported calls. An undersaturated call does not
check an incomplete tuple of arguments. The check is a fatal diagnostic on
mismatch, and charges bounded work per annotated argument, wrapper and axis.
Guards visit only the actual Optional or Result payload: absence and a Result
branch without a refinement bind no dimension slots. Wrappers on a shape path
are limited to 16.

An output refinement without computed dimensions requires a static proof:
for example, literal `form` or
`arr.reshape` shapes, permutations, trailing-axis broadcasts, reductions and
matrix or explicit axis contractions can establish dimensions. A result marked
with `_` requires proof of rank but not of that axis's size. If the compiler
cannot prove a result shape, leave the result dynamic. Ordinary runtime array
checks still apply; a shape proof alone does not establish volume, arithmetic
safety or resource admission.
Known callable references can carry shape facts for supported literal-axis
permutations, reductions, scans and rank maps through composition and
saturated application. Computed configurations and opaque callables can
leave a dynamic shape; neither the summary nor proof changes operand
evaluation or runtime array checks.
For a shaped Result the proof applies to the
annotated branch, not to whether that branch will occur. Direct dense
`@>/` and `@//` under concrete Optional and Result preserve the input
shape in the present or successful array; a Result error keeps its own
payload and does not inherit the input shape. For example,
`lin.solve` returns a successful array with the shape of its vector or matrix
right-hand side, or an ordinary typed error such as `singular`.

```flux
<< "lin"
solve/2 : array[q | ~n ~n] -> array[q | ~n] -> array[q | ~n] ^ linerr =>
    lin.solve $1 $2
```

A callable result axis may also use a bounded prefix computation, built from
`(+ D1 D2)` and `(* D1 D2)`. An operand may itself be a computation.
Leaves are unsuffixed naturals or dimension variables bound by a direct
shaped array input. One extent expression may contain at most 16 levels and
127 nodes, counting both operators and leaves. Subtraction, wildcard
operands, and dimension arithmetic in input shapes are not admitted.
A computed result contract may not use slots supplied only by an Optional
or Result input branch, since that branch might not run. The type checker
still rejects an established contradiction. It can track simple facts such
as the extra seeded-scan cell. Every computed result contract checks
the shape after a successful return, including when the same fact is
available statically at a call site. The check uses native-index checked
arithmetic, computes the left and right operands before their authored
operator, and charges work per operator. Static proof simplifications never
change this order or mask overflow. The check applies to saturated direct and
first-class calls and visits only shaped result branches present in the
value. Existing constant/variable-only output contracts still need a static
proof. These contracts do not introduce a general arithmetic solver.

```flux
flat_matrix(x: array[z | ~m ~n]): array[z | (* ~m ~n)] :=
    form [# x] (,. x)
prefixes(x: array[z | ~n]): array[z | (+ ~n 1)] := \: &+ 0z x
twice(x: array[z | ~n]): array[z | (+ (+ ~n 1) 1)] := prefixes (prefixes x)
```

A shaped array may use one named leading variadic frame, written
`array[a | ~frame... SUFFIX]`. The ellipsis is attached to its name.
A direct array input binds the frame to every axis before its fixed suffix;
the frame may be empty. One callable may bind up to eight distinct frame
names. Occurrences of the same name match the observed rank and extents
exactly. Distinct frame names bind independently: they do not establish
equality, incompatibility, or a broadcast relation. A frame name cannot
also name a scalar axis. A result refinement may retain a frame from a
direct array input even under Optional or Result. A possibly inactive
input branch cannot supply that binding. Known call sites propagate the matching frame
and suffix of a successful result. Dynamic inputs and returns are checked
at saturation and return, respectively. No inferred variadic unification
is performed.

```flux
carry(x: array[z | ~frame... ~n]): array[z | ~frame... ~n] := x
compatible(a: array[z | ~frame... 2], b: array[z | ~frame... 3]): array[z | ~frame... 2] := a
choose(a: array[z | ~x... 2], b: array[z | ~y... 3]): array[z | ~y... 3] := b
```

A callable may explicitly relate two independent input frames to a fresh
result frame with a single `broadcast` qualifier. The inputs must be
distinct frame names bound by direct array parameters; the output name
counts toward the frame-slot limit and must occur in the result. The relation
uses ordinary trailing-axis broadcast compatibility, including empty
extents and rank zero. It does not add or remove trailing cell axes, or
perform broadcasting on any value.

```flux
combine(a: [|z | ~left... 2], b: [|z | ~right... 2]): [|z | ~out... 2] | broadcast ~left ~right ~out := + a b
```

Known inputs can establish the exact derived frame or reveal a contradiction.
Otherwise, after evaluating all arguments and checking their input contracts,
a saturated call derives the frame before it enters the body. A normal return
checks an actual shaped result branch against that frame. Reification and
partial application do not run the relation early. This limited relation
does not provide arbitrary dependent shape equations.

Known named references, partial applications, literal tuple applications and
recognised compositions can carry proven shapes through first-class calls.
A literal-rank modifier preserves its known array frame. Mapping a known
callback over Optional or Result carries its proof on the mapped branch.
Arbitrary higher-order calls, other nested containers and anonymous
lambda annotations do not gain shape guarantees. `flux interface`
and `:sig` expose the checked shape contracts; the ordinary element-type scheme
is unchanged. See [shape frames](../examples/mathematics/shape-frames.flx)
for independent and explicitly broadcast frames, and
[matrix products](../examples/mathematics/matrix-products.flx) for
the underlying array operations.

### Cells, frames and windows

A trailing rank-K *cell* uses the last K axes of its array. The remaining
leading axes form its *frame*. Rank-zero cells are arrays of shape
`[]`, not unboxed scalars.

| Operation | Contract |
| --- | --- |
| `arr.rank K F A` | Pass each trailing rank-K cell of A to F. K cannot exceed the rank of A. Collect results in the frame shape, without implicitly stacking array-valued results. `arr.rankmap` is the same operation. |
| `arr.rank2 [KA KB] F A B` | Pass trailing rank-KA and rank-KB cells to a checked binary function. Broadcast only the two frames, using the ordinary trailing-axis rule. The two cell shapes and element types need not match. Collect results in the broadcast frame shape. |
| `arr.stack S CELLS` | Append cell shape S to the frame shape of the dense array of dense cells. Every present cell must have exactly shape S. The explicit shape remains meaningful even for an empty frame. |
| `arr.window AXES WIDTHS A` | Take a shared-storage view of every full unit-stride window. AXES lists distinct one-based axes; WIDTHS supplies one positive natural width per axis. Shorten each selected axis to `max(length - width + 1, 0)`, then append the window widths in their supplied order. No axes returns a view of the original shape. |
| `arr.@[] AXES WIDTHS F A` | Apply a unary callback to each dense window cell. Use the same axes, widths, frame shape and cell order as windowing followed by rank mapping. The callback's result is one element of the frame, not an extra axis. |

Rank callbacks run once per frame coordinate in logical row-major order.
An empty frame makes no calls; an existing coordinate with a zero-width
cell supplies an empty array. Use rank mapping on window cells, as in the
[sampled sensor example](../examples/mathematics/tensor.flx), or use
`arr.@[]` when only the callback results are needed. The qualified form
requires importing `arr` (an import alias can replace that qualifier);
the sequence form `@[]` requires no import.

| Operation | Contract |
| --- | --- |
| `arr.gather AXIS INDICES A` | Replace the selected axis length with the number of indices and select slices in the listed order. Repeated indices repeat the slice. |
| `arr.scatter AXIS INDICES REPLACEMENTS A` | Return an array with A's shape and element type, replacing the selected slices immutably. REPLACEMENTS must have A's shape except that AXIS has length `# INDICES`; it does not broadcast. The last occurrence of an index wins. |

Both operations return `?array[a]`. The axis and indices are one-based.
An invalid axis or inconsistent replacement shape is a diagnostic; a
zero or out-of-range index gives absence. Gather checks its indices before
admitting the output shape; scatter checks the replacement shape first.
An empty index list gives a zero-width gathered axis or an unchanged
scattered array.

### Elementwise operations and broadcasting

Array lifting includes `+`, `-`, `*`, `/`, `//`, `%`, `**`, `-:`, absolute
value, `math.sqrt`, ordinary comparisons (`=`, `/=`, `<`, `<=`, `>`, `>=`),
Boolean `~`, `&&`, `||` and conversions `:n`, `:z`, `:d`, `:q`, `:r`, `:cx`.
Unary operations preserve shape; comparisons yield `array[b]`.
Each element uses scalar domain, promotion, scale and approximation rules.
Lifted `*` is elementwise.

Scalars broadcast over arrays. Array pairs align trailing axes (missing
axes count as length one); lengths must be equal or one must be a
singleton and expand to the other. Zero with one yields zero; zero with
a longer axis is incompatible. Sequences and arrays do not broadcast
together. Shape checks precede element operations, also in first-class
calls. Annotate ambiguous array or sequence forms.

Whole-array `==` returns one Boolean for compatible, equality-supporting
elements. It compares shape and corresponding elements without
broadcasting; unlike shapes differ even when both are empty. Arrays
are not hash keys.

### Attached axis and rank qualifiers

A sum can select multiple distinct original axes, as in `+/[1 3] A`.
Each lane starts at the additive identity and traverses the selected axes in
authored order, last specified axis fastest; there is no reassociation into
separate axis sums. Remaining axes retain their original order. `+/[*] A`
selects all axes in their original order and yields a rank-zero dense array,
including the additive identity for an empty input.

A bracket immediately attached to one of these operators is a lexical
qualifier, not a sequence operand. Apart from the all-axis sum wildcard,
the qualifier contains only literal natural numbers. Axes are one-based; trailing cell ranks can be zero.
Ordinary unqualified operators keep their existing types and use whitespace
before a sequence operand. Computed configurations remain available through
the qualified `arr` functions.

| Syntax | Checked operation |
| --- | --- |
| `+/[AXIS] A` | Intrinsic numeric sum along the chosen axis, with the same identity and ordered arithmetic as final-axis `+/`. |
| `@/[AXES] F A` | `arr.red` for one axis or `arr.reds` for several axes. |
| `/:[AXES] F INIT A` | `arr.fold` for one axis or `arr.folds` for several axes. |
| `\:[AXIS] F INIT A` | `arr.scana`. |
| `\|:[PERM] A` | `arr.axes` with the complete permutation. |
| `.:[AXIS] INDICES A` | `arr.gather`. |
| `.=[AXIS] INDICES VALUES A` | `arr.scatter`; this returns a new array, never mutating its operand. |
| `@[][AXES] WIDTHS F A` | Dense window application, `arr.@[]`. |
| `@:[RANK] F A` | Unary trailing-cell mapping, `arr.rankmap`. |
| `@:[LEFT RIGHT] F A B` | Binary trailing-cell mapping, `arr.rank2`. |
| `@:[R1 R2 R3 …] F A B C …` | Apply a checked callback to one trailing cell per array; broadcast the leading frames. |

In particular, `@:[0]` passes rank-zero arrays rather than scalar elements.
The rank forms retain the existing frame-shape checking and do not stack
array-valued callback results. One to 63 rank entries fix the number of
array operands before inference. The attached forms do not require imports.

### Reduction, scan and contraction

`+/`, `*/`, `>/`, `</`, `&&/`, `||/`, `@/` and seeded `/:` reduce
the final axis and remove it. A vector thus yields a rank-zero array;
rank zero has no axis to reduce or scan. Outer cells are visited in
row-major order, with each reduced axis traversed left to right.

- Sum, product and Boolean reductions keep scalar semantics and empty
  identities zero, one, true and false.
- Extrema and `@/ F A` yield optional cells, absent when empty. Only
  elements after the first invoke F.
- `/: F SEED A` folds from SEED. `\: F SEED A` and `arr.scan F SEED A`
  include the seed and extend the last dimension by one.

`arr.red AXIS F A`, `arr.fold AXIS F SEED A` and `arr.scana AXIS F SEED A`
choose an existing one-based axis for unseeded reduction, seeded
fold or scan. `arr.reds AXES F A` and `arr.folds AXES F SEED A` reduce
distinct one-based axes together, keeping the unselected axes in their
original order. The last selected axis varies fastest within a cell.
An empty AXES list makes each original element a one-item cell.
`arr.reds` returns an array of optionals, using the first item as the
accumulator for each nonempty cell. `arr.folds` starts each cell at SEED,
whose type may differ from the element type. An empty frame makes no
calls; empty cells give absence or the seed (`arr.scana` emits the seed
once per empty cell). Callbacks do not implicitly execute actions,
propagate results or unwrap optionals.

| Operation | Contract |
| --- | --- |
| `*/. A B` | Equivalent to `arr.dot`: multiply and sum equal-length rank-one arrays; return a scalar. |
| `*/: A B` | Equivalent to `arr.mul`: multiply rank-two arrays of shapes `[m k]` and `[k n]` to obtain `[m n]`. |
| `arr.diag A` | Return the main diagonal of a rank-two array as a rank-one array of length `min(m,n)`. |
| `arr.zip F A B` | Apply a checked binary function to broadcast pairs. |
| `arr.outer F A B` | Apply F to pairs in A-major then B order; concatenate the input shapes. |
| `*/# L R A B` | Equivalent to `arr.contract`: pair axes listed in L and R. The lists must have the same length; each paired dimension must agree. The output shape concatenates the unselected axes of A and B, each in original order. |
| `arr.conv AXES KERNEL A` | Valid convolution over distinct one-based axes. Match one positive kernel dimension to each axis; output shape is the window frame, without appended cell axes. Flip kernel weights on every selected axis; traverse each input window in row-major order over the supplied axes. |

The symbolic forms need no import and admit references (`&*/.`, `&*/:`,
`&*/#`) and tacit prefix application. Their arities are always two, two
and four; an operand's rank never changes the operation. Write `*/ .field R`
if a product reduction is followed by a field selector.

Contractions and convolution use a checked common scalar domain and
accumulate left to right from its zero. `*/#` follows the supplied axis
order within a contraction cell and gives zero for an empty cell.
No contracted dimensions broadcast. Contracting all axes returns a
rank-zero array, unlike scalar `*/.`. Two empty axis lists denote a
tensor product: multiply the paired elements without adding zero.
Convolving over no axes requires a rank-zero kernel and likewise only
multiplies each element by its weight. The multiply-accumulate steps
count toward the execution budget.

### Attached fold and scan derivatives

In canonical source, attach `/` or `\` to a lexically known binary
callable name such as `minus/` or `math.hypot\`. The derivative is unary:
supply one collection, use it tacitly, or reify the whole derivative
with `&`. A lexical value with the same name is not a direct callable.
The declaration spelling `name/N` still determines declared arity;
separating the callable and punctuation preserves ordinary application.
Intrinsic `+\` and `*\` use the same inclusive scan; their existing
reductions `+/` and `*/` keep the original empty identities.

Attach `/:` or `\:` to a binary callable to derive a seeded fold or scan.
The seed precedes the source, as in `combine/: seed xs`. Dense fold accepts
an attached ordered axis list (`combine/:[1 3] seed a`); dense scan accepts a
single axis (`combine\:[2] seed a`). The scan includes the seed as its first
result per lane, like the corresponding unqualified seeded scan.

```flux
minus(a:z,b:z):z := - a b
difference := minus/ [10z 3z 2z]
running := minus\ [10z 3z 2z]
```

These yield `?1 5` and `[10 7 5]`. Reduction is seedless and left ordered;
an empty sequence gives absence. Inclusive scan starts with the first
element and returns one prefix result per input element, preserving
empty and singleton inputs without calling the reducer. It does not
add an initial seed; `\: F SEED XS` is the separate seeded operation.

For an array, `f/[AXES] A` reduces one or several one-based axes
using the same order and optional-cell contract as `@/[AXES]`.
`f\[AXIS] A` scans one existing axis without changing the shape;
each lane is inclusive and ordered. These callbacks need not be
associative, and the derivatives do not fuse, reorder, or execute
any returned action. In old source, review juxtaposed punctuation where
it was intended as independent tokens.

### Attached map and contraction derivatives

In canonical source, `R/F` attaches a mapping callback to a reduction.
`F` can be a lexically known unary callable, attached projection path,
or parenthesized unary tacit section. A lexically known binary callable
takes two strict sequences of equal length; its arguments are paired
by position. The mapper is evaluated once, before both sources. The
sources must have equal lengths and the mapped buffer must be admitted
before any callback runs. Pairs are not materialized as a separate tuple
sequence; the entire ordered map still completes before the reducer runs.
Neither a callback nor an action returned in a mapped element is executed
implicitly beyond this checked application.
With a dyadic mapper, an attached pair of equal-width natural axis vectors
is also accepted, for example `+/*[[2 1] [3 1]] a b`. Vectors retain the
written order and use the same checked paired-axis kernel as `arr.contract`
or the corresponding generic contraction. The existing `[a b]` shorthand
selects one axis on each operand.

```flux
xs := [1z 2z 3z]
ys := [4z 5z 6z]
squares := +/(* . .) xs
dot := +/* xs ys
```

These yield `14` and `32`. Intrinsic reducers such as `+` and `*`
keep their ordinary identities. A general named reducer is seedless,
folds left, and produces absence on an empty sequence. Reify the
whole form with `&`. Spaced `+/ .field X` remains an ordinary
sum of a projection; attachment is what introduces the derivative.
A positional selector can be written as a parenthesized mapper,
so older compact projection spellings such as `*/.1` keep their meaning.

With a binary mapper, `R/F[L R] A B` pairs one existing one-based
axis from each dense array, without broadcasting the contracted
extents. The output frame concatenates the unselected axes of A
and B in their original order. The checked generic operation maps
every pair in a cell before folding left, returning one optional
per cell (absence for an empty cell). It visits cells in frame
order. `+/*[L R]` selects the established numeric contraction
with its typed zero and ordered multiply-accumulate semantics.
Neither form asserts associativity or authorizes reassociation.

### Indexed sequence operations and limits

| Operation | Contract |
| --- | --- |
| `arr.windows W XS` | Return full, overlapping windows of positive natural width W in input order. A wide window yields no rows. |
| `@[] W F XS` | Apply a unary callback of type `[~a] -> ~b` to each full window in sequence XS. Return the ordinary sequence of results `[~b]`. |
| `arr.select IS XS` | Gather by one-based natural indices, allowing duplicates and reordering. Return absence if any index is invalid. |
| `arr.grade KEY XS` | Return a stable ascending permutation of one-based indices. Evaluate KEY once per item; keys must satisfy `ord`. |
| `arr.permute IS XS` | Reorder by a complete permutation. Reject missing, repeated or invalid positions. |

Shapes, counts and permutations are checked before output allocation
or callbacks. All modes observe logical view order, numeric domains
and rounding; reductions and contractions do not reassociate or use
fused multiply-add. Host resource errors are fatal in either mode.

The host sets [reference limits](implementation.md#runtime-policy)
before execution, including rank, dimensions and logical elements.
[Dense storage](implementation.md#machina-execution) is an implementation
choice. See [dense views](../examples/mathematics/dense-views.flx),
[checked contractions](../examples/mathematics/matrix-contraction.flx)
and [axis reductions](../examples/mathematics/axis-reduction.flx).

### Window application

`@[] W F XS` takes the same full, overlapping, unit-stride windows as
`arr.windows W XS`. W is a positive natural; zero is a diagnostic
and a width greater than the source length yields no windows, even for
an empty source. There is no padding or partial window. Operands
evaluate exactly once, left to right, before window admission. After
admission, the generic path calls F once per window in source order.
The [checked shortcut](implementation.md#numerical-execution-plans)
retains the result, ordering and logical work.

The window and neighborhood operations collect callback values
without unwrapping optionals or results or forcing actions. Fatal
callback errors stop traversal. Prefer `&(@[] 3n +/)` for a reusable
function (use `@=` for computed captures); `@>[] W F` still evaluates
W then F at construction, deferring callbacks until invocation.
Omit the source in a unary tacit body or write it explicitly, as in
`roll/2 => @[] 3n +/ $2`. See [moving summaries](../examples/tacit/windows.flx)
for sequence and dense windows.

### Sequence neighborhoods (Vicinitas)

These operators apply a unary callback `[~a] -> ~b` to ordinary sequence
slices and collect the resulting values in an ordinary `[~b]`.

| Operation | Callback order and slices |
| --- | --- |
| `@[ F XS` | Nonempty prefixes from shortest to longest: first the initial item, then add one item on the right each time. |
| `@] F XS` | Nonempty suffixes from longest to shortest: start with the complete input, then omit one more item from the left each time. |
| `@][ W F XS` | Consecutive nonoverlapping blocks from left to right. W is a positive natural width; keep the final short block if there is one. |

An empty source produces no slices and makes no callback calls. Zero block
width is a diagnostic, including for an empty source. The operands
evaluate once from left to right. After that, aggregate element and
memory admission and logical slice-copy work precede all callbacks.
Prefixes and suffixes copy `n(n + 1) / 2` element slots in total for
length n; blocks copy n slots. Ordinary callback work and result
allocation remain subject to the evaluator's limits.

These are sequence-only operators; `arr.@[]` is for full dense windows.
They use the [same callback and payload rules](#window-application).
Omit the source in unary tacit bodies, as in `totals => @[ +/` or
`chunk_totals => @][ 2n +/`. See
[sequence neighborhoods](../examples/tacit/neighborhoods.flx).

In canonical 0.47 source, an adjacent `@[` could instead start an
ordinary application whose first operand is a sequence literal. Keep
the older boundary by writing `@ [`. The
[0.48 converter](migration.md#intermediate-conversion-targets) can insert this space
without changing `@[]`, `@[:`, comments, or literals.

## Relational operations

Joins take left and right key functions, then left and right tables.
Each key function takes a row; both return the same hashable type,
without dynamic coercion.

| Operation | Result |
|---|---|
| `*= keyL keyR left right` | Inner join; pairs `(a,b)` |
| `*? keyL keyR left right` | Left join; pairs `(a,?b)` |
| `df.semi keyL keyR left right` | Left rows with a right match |
| `df.anti keyL keyR left right` | Left rows with no right match |

Pair-emitting joins preserve left order and right match order within
each left row, including all duplicate combinations. Left joins pair
unmatched rows with absence; semi and anti emit each retained left
occurrence once. Key callbacks run once per keyed row, right first.
Tuple keys compare componentwise; absent optional keys match, unlike
SQL NULL. An absent field is distinct from an absent right row.
Empty results retain the checked paired or left schema. See
[joins, duplicate matches and absent keys](../examples/tables/joins.flx).

`=:` forms a dictionary of groups. `df.agg KEY SUMMARIZE T` groups T by
KEY, then calls SUMMARIZE with the key followed by the group table.
Groups follow first key appearance and retain row order. Empty output
uses the checked schema without calling a sample summarizer. Grouping
obeys the [host limits](implementation.md#runtime-policy). See
[compound-key aggregation](../examples/tables/aggregation.flx).

| Qualified alias | Equivalent form |
| --- | --- |
| `df.sort KEY T` | `>: KEY T`: sort ascending, retaining order among equal keys |
| `df.concat L R` | `+: L R`: concatenate matching schemas, retaining duplicates |
| `df.take N T` | `[: N T`: take up to N leading rows |
| `df.drop N T` | `:] N T`: discard up to N leading rows |

`table` exports the same aliases, with the operators' arities and types.

`df.distinct` keeps the first occurrence of each comparable full row.
`df.union` does so over left then right rows, keeping the left schema's
field order. `df.select` builds a table from a checked function returning
a closed row for each input; field labels specify selection, order and
renaming. `df.extend` appends nonconflicting named columns of matching
height. `df.dropna` keeps rows whose chosen optional is present;
`df.fill` fills absent optionals in a sequence with a supplied default;
`df.present` removes absences without reordering payloads. Present zero
is not missing. See [set operations](../examples/tables/duplicates.flx),
[nullable transformations](../examples/tables/missing.flx) and
[calibration reconciliation](../examples/applications/calibration/README.md).

## Actions and typed failure

`?a` represents absence or presence, `a^e` recoverable failure or success,
and `!a` suspension; see [type precedence](#types-and-inference).

- `! =>` constructs a suspended action from its indented body. `! ACTION` runs it only in an effect
  context. Calling `print VALUE` constructs rather than runs the write.
  Functions and lambdas are pure, but can return suspended actions.
- `^ =>` wraps the body's final value as success after ordered evaluation.
  It allows no new effects and does not flatten a result-valued tail.
- `^: ERROR` evaluates ERROR once and exits the nearest lexical fallible
  boundary. `^? RESULT` evaluates RESULT once, unwraps one success layer
  or propagates failure there. Exits agree on one error type. Function
  bodies, lambdas and suspended actions start a new boundary context;
  ordinary blocks, pipelines and recovery arms do not.
- `^= RESULT =>` passes success through or evaluates the first matching
  indented error arm. Exhaustive nominal alternatives or a
  catch-all are required; non-nominal errors need a catch-all.
  Constructors match by identity, binding immediate payloads in order
  within the arm; `_` discards and a catch-all name binds the whole error.
  Duplicate, wrong-arity and unreachable alternatives are invalid.
  Returning arms agree with the success type.

Propagation preserves diagnostic origin; raising creates a new origin.
Discarded results are static errors, including unused pipeline results.
Fatal errors (e.g. division by zero and forcing an absent optional) are
not recoverable. Failure does not undo completed effects.

### Checked host-action bounds

A root value or directly declared function can attach a closed host capability
bound to the outer Action result. Write `!{file_read} T` for a plain action,
`!{file_read}<T^E>` for a fallible composed action, or `!{file_read}<?T>`
for an optional composed action. `!{} T` explicitly proves an empty bound.
The underlying plain or composed kind matters: changing its annotation does
not wrap, unwrap, execute, or otherwise convert the action.

```flux
<< "act"
say(text:s): !{console_output} (()^ioerr) := print text
value : !{} z := act.pure 42z
```

The bound concerns one explicit execution, not construction. If the action
returns another suspension, that inner suspension is still unexecuted and
its separate requirements are not folded into the one-force bound. Known
mapping callbacks may return an unforced action; bind and ordered action
traversal also count forcing the callback's result. Bounds are conservative:
a skipped branch may require a capability that is never used on that run.

The independent HIR checker derives a bound from the checked body; an
unknown or larger requirement does not validate a closed claim. Only
lexically known action flow can be proved. Unqualified `!T` is not a
claim of no effects; neither pure return types nor an opaque callback
establish that it requires no host access. Interfaces and REPL
inspection expose admitted bounds on known declarations.

A directly declared root function can bind a distinct whole-row variable
on each plain Action parameter, using `!{~name} T`. Its result can list
fixed capabilities and any of those variables, forming their set union:

```flux
<< "act"
sum(a: !{~left} z, b: !{~right} z): !{~left, ~right} z := @::2 + a b
pending : !{} z := sum (act.pure 17z) (act.pure 25z)
```

At a statically known call the variables are replaced with the admitted
requirements of the corresponding arguments. An opaque action substituted
for a participating row variable preserves unknown, not the empty set.
A quantified declaration is checked independently under its own variables;
it cannot omit a potential fixed capability or input row, or take a
recursive declaration's desired bound as proof. Plain and composed returns
retain their existing single-execution and short-circuit meanings.

This is direct signature and known-call refinement, not unrestricted
structural or higher-rank effect types. A parameter cannot mix its variable
with fixed capabilities or other variables; an output variable must bind
at a parameter. Local, nested, and indirect polymorphic effect contracts
are not inferred. Arbitrary function values and constructor-polymorphic
evidence remain conservative where their action requirements cannot be
proved.

A bound grants no capability. Host checks still run immediately before
each external operation. In particular, a skipped or never-forced action
does not check or consume host authority.

### Pure environment and state

The reusable source modules in the [Reader and State example](../examples/modules/effects/reader-state.flx)
encode a Reader as `env -> a` and State as `s -> (a, s)`. Reader bind
supplies the same immutable environment to both stages; `local` adapts the
environment before running the inner computation. State bind sends the state
returned by the first stage to the continuation. Its applicative runs the
function transition before the argument transition. Neither module introduces
mutable bindings or executes a returned action.

The explicit state and Result encodings distinguish discarding state on
typed failure (`s -> ((a, s)^e)`) from retaining state alongside a typed
failure (`s -> ((a^e), s)`). Both stop dependent continuation on failure
and neither rolls back host effects. These source modules use ordinary
checked functions, not implicit contextual instances or a generic transformer.

### Explicit transformers for a checked outer context

The [transformer source modules](../examples/modules/effects/transformers.flx)
provide qualified `pure`, `lift`, `map`, `ap`, `bind`, and `recover` for
`~m[?~a]` and `~m[~a^~e]`. The outer context is selected statically; the
qualified operation explicitly chooses the inner policy. An inner absence or
failure skips its continuation; an outer absence or failure follows the
outer context's usual rule. For example, Sequence preserves a single failed
inner element as an alternative, and Action defers all execution and runs
the function side of applicative application first. Insertion of existing
values through `pure` is strict. `lift` changes the payload under the outer
context without executing an action. Result recovery may explicitly change
the error type; fatal diagnostics are not recoverable by these modules.

These qualified operations work over ordinary nested types; they do not
change which context ordinary symbolic bind selects. Bind on
`~m[?~a]` or `~m[~a^~e]` alone is still outer-only. To select the
transformer policy in symbolic operations, explicitly wrap the computation
in one of the nominal source-library types.

#### Nominal transformer policies

[OptionalT and ResultT](../examples/modules/effects/nominal-transformers.flx)
wrap `~m[?~a]` and `~m[~a^~e]`, respectively. The checked constructor
identity fixes the outer head and, for ResultT, the inner error type.
Within one bind, that error type cannot change. Qualified recovery can
supply a new error type; neither alternative nor recovery catches fatal
diagnostics.

[ReaderT, StateT and WriterT](../examples/modules/effects/nominal-environments.flx)
make the environment, state or log explicit in the representation.
ReaderT reuses the same immutable environment across both phases of
application or bind. StateT passes the successful next state to the
following computation. With Result outside the value/state pair, failure
does not return a final state; putting a Result inside a state-bearing pair
can retain it. Neither order rolls back completed effects.
See the [ordering example](../examples/modules/effects/reader-state-order.flx).

| Nominal wrapper | Map `@:` | Introduction `@1` | Application `@::` | Bind `@>>` |
| --- | --- | --- | --- | --- |
| OptionalT | Base Functor | Base Applicative | Base Monad | Base Monad |
| ResultT | Base Functor | Base Applicative | Base Monad | Base Monad |
| ReaderT | Base Functor | Base Applicative | Base Applicative | Base Monad |
| StateT | Base Functor | Base Applicative | Base Monad | Base Monad |
| Compose | Functor on both heads | Applicative on both heads | Applicative on both heads | Not registered |
| WriterT | Qualified operations only | Qualified operations only | Qualified operations only | Qualified operations only |

The table gives the requirements for concrete operations on each
wrapper. A polymorphic class qualification must admit all of that
class's operations (see [nominal contextual instances](#nominal-contextual-instance-declarations)).
For OptionalT and ResultT, application runs the function computation
first; an inner absence or failure skips the argument computation.
StateT application uses the state produced by the function computation
when running the argument computation. [Compose](../examples/modules/effects/composition-demo.flx)
defines independent Applicative application through both underlying
contexts; arbitrary nested monads do not acquire bind.

WriterT does not register symbolic contextual methods. Choose a monoid
explicitly when combining logs. The same log type can support more than
one monoid; the type alone does not select a combination. The preceding
log is combined before the following one.

Constructing, wrapping, mapping, applying, or binding a transformer does
not implicitly execute an Action. If an underlying value is a suspension,
expose it with the qualified unwrap or run operation, then force it with
`!` inside an action boundary. Each force repeats the underlying effects.

### Combined fallible actions

`!^ =>` constructs a suspended `!(a^e)` from its indented body; it runs
only by explicit execution or as the final entry. With no tail, success is unit;
otherwise the tail supplies success without flattening a result.

Bare `! ACTION` at the body margin is a statement even at the end:
propagate failure from `()^e`, discard unit success, or accept an
infallible unit action. Bind or handle non-unit successes; use a grouped
expression such as `(! action)` for a final value. In an ordinary
`! =>` body the final expression retains its value. This shorthand does
not apply in initializers, arguments, pipelines, arbitrary result-valued
statements or nested ordinary blocks. Explicit `^?`, `^:` and `^=`
still apply; nested suspended actions start independent boundaries.

Convert heterogeneous errors explicitly. An unconstrained error type
defaults to unit. The first propagated failure keeps its origin and stops later
statements without undoing completed effects. See
[fallible actions](../examples/io/fallible-actions.flx) and
[array-and-tacit script](../examples/mathematics/array-tacit-script.flx).

The final entry exits with status 0 for unit or a natural in 0–255,
directly or inside success. Uncaught failure exits 1 with a diagnostic
on stderr; recovered errors produce no terminal diagnostic. See
[stdin](../examples/io/streams.flx) and
[optionals](../examples/library/optionals.flx).

## Source modules and native namespaces

`<< math : alias` imports a registered native namespace. Quoted native
names also remain valid. Source module paths must be quoted, as in
`<< "./geometry.flx" : geometry`. A valid registry name or source basename
supplies the default alias. Source imports resolve relative `.flx` paths
from the importing file's canonical directory, not the working directory.
Dot and parent segments are allowed; absolute paths, remote downloads
and packages are not.

`>> name` or `>> first second third` exports one or more names.
The parenthesised list `>> (first, second, third)` remains valid.
Public callables need complete
signatures, public values need annotations, and public nominal types
expose their schema or alternatives. Interfaces cannot expose private
nominal types. Exported function values remain values, requiring `@`
or `@@`. Export names and arities are discovered before parsing the
importer; types are checked after linking. Qualify public members
(including source types and constructors) with the import alias.
Private and transitive names are not implicitly re-exported.

A module can use a native alias and export its own typed wrapper:

```flux
<< math : m
>> root

root : q -> r => m.sqrt
```

The loader keys modules by canonical path and reports dependency
cycles with their import chain. Dependencies cannot have script entries.
Diamonds share nominal identities and initializers. Each execution runs
dependency initializers once in dependency order before the root entry;
checking runs no initializers or actions. Diagnostics retain original
file coordinates. Native imports expose error constructors (the
prelude provides `ioerr`): CSV recovery uses bare `fileerr e`; see
[linear algebra](#linear-algebra) for qualified `lin`/`num` errors.
See [geometry](../examples/modules/geometry/demo.flx) and
[transformations](../examples/modules/transformations/demo.flx).

## Standard library and host

These signatures list fixed operands in call order, not annotation
syntax. See the [registry](../src/core/registry/mod.rs) for names and aliases,
and [relational operations](#relational-operations) for `df`. The
[mathematical library maintenance guide](mathematica.md) explains how to
audit exported names, checked kernels and Flux-authored alternatives.
Use `stat` for statistics; see
[compatibility contracts](#statistical-compatibility-operations) for
older library operations that remain available. The `flux doc` index
distinguishes current operations from those recognized but unavailable.

| Operation | Type |
|---|---|
| `print VALUE`, `io.print VALUE`, `io.println VALUE` | `a -> !(()^ioerr)` |
| `io.read PATH` | `s -> !(s^ioerr)` |
| `io.write PATH TEXT` | `s s -> !(()^ioerr)` |
| `io.exists PATH`, `fs.exists PATH` | `s -> !(b^ioerr)` |
| `io.readln` | `!((?s)^ioerr)` |
| `fs.ls PATH`, `fs.mkdir PATH` | `s -> !([s]^ioerr)`, `s -> !(()^ioerr)` respectively |
| `fs.base PATH`, `fs.join LEFT RIGHT` | `s -> ?s`, `s s -> s` respectively |
| `sys.args`, `sys.pid`, `sys.env NAME` | `![s]`, `!n`, `s -> !((?s)^ioerr)` respectively |
| `clock.now`, `clock.monotonic` | `!(z^ioerr)`, `!(n^ioerr)` respectively |

Print appends a newline. File operations use the working directory and
host permissions: reads need bounded regular UTF-8 files, writes create
rather than clobber, and a missing path gives successful false for
`exists` without guaranteeing later access. `fs.ls` sorts basenames and
rejects non-Unicode names; `fs.mkdir` creates one level. Base and join
are lexical, not containment checks.

`sys.args` returns only arguments after CLI `--`; `sys.env` distinguishes
missing values from invalid host text; `sys.pid` returns the process ID.
`io.readln` strips LF and its preceding CR, retaining a bare final CR.
EOF is absence; a blank line is present. Invalid UTF-8 or over 1 MiB
is an error; oversized reads need not drain the line.

Import `clock` to construct suspended observations. Each force reads
the host anew. `clock.now` is signed nanoseconds relative to the Unix
epoch and may jump; it is not an elapsed-time measurement.
`clock.monotonic` is nonnegative nanoseconds from the supplied host's
monotonic origin; compare ticks only within the same origin. Nanoseconds
are the unit, not a guarantee of host clock resolution. A host may
supply a simulated clock or decline observations. Restricted hosts must
grant the clock capability before the provider is called. These are exact
integer counts, not first-class instant or duration types. No sleep,
entropy, or time-zone operation is introduced here.

`ioerr` alternatives `missing s`, `denied s`, `exists s`, `readerr s`,
`writeerr s`, `encoding s` carry the operation subject (e.g. path, stream
or variable), not the OS diagnostic. Rust hosts can inject regular-file
input, buffered stdin, arguments and output, not filesystem writes,
directories or process metadata. See [files](../examples/io/files.flx)
and [arguments](../examples/io/arguments.flx). Configured cumulative
I/O quotas and runtime resource failures are fatal, not typed I/O outcomes;
see [runtime policy](implementation.md#runtime-policy).

### Mathematics (Mathesis)

Import `math`, `poly` or `num` for these namespaces; they add no prelude names.

#### Elementary and special functions

`math.pi`, `math.e` and `math.tau` are nullary approximate constants.
X is the sole operand where no operand list is shown.

| `math` members | Scalar contract |
| --- | --- |
| `floor`, `ceil`, `trunc`, `round` | Numeric X to `z`, toward −∞, +∞, zero, or nearest with ties to even, respectively. Exact inputs round exactly. |
| `sign`, `frac`, `recip` | Sign is −1, 0 or 1 as `z` (both real zeros give 0). Fraction is X minus truncation in X's domain, preserving decimal scale. Reciprocal is exact `q` or approximate `r`; zero is invalid. |
| `exp`, `expm1`, `ln`, `log10`, `log1p`, `log BASE X` | Exponential and logarithms. Logs need positive X, except `log1p` needs X > −1. A log base is positive and not 1. |
| `sqrt` | Square root to `r` from a nonnegative `n`, `z`, `q`, `d` or `r` value. Lifts over one sequence or dense array level, using the same scalar calculation for each item. |
| `pow BASE EXP`, `root DEG X`, `hypot X Y` | Real power, positive natural-degree root, and Euclidean length. Negative bases in `pow` require an integral exponent; zero to a negative power is invalid and `pow 0 0` is 1. Negative radicands require odd degree. |
| `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2 Y X` | Circular functions in radians; `asin` and `acos` require X in [−1,1]. `atan2` accounts for the quadrant and rejects the origin. |
| `sinh`, `cosh`, `tanh`, `asinh`, `acosh`, `atanh` | Hyperbolic functions; `acosh` needs X ≥ 1, `atanh` needs −1 < X < 1. |
| `rad`, `deg` | Convert degrees to radians or radians to degrees, respectively. |
| `gamma`, `lgamma`, `beta X Y`, `erf`, `erfc` | Gamma, log absolute gamma, beta, and the error function and its complement. Nonpositive integers are gamma poles. Beta requires two positive arguments. |

The exponential, logarithmic, trigonometric and special functions take
and return finite `r`. Exceptions are `sqrt`'s numeric argument and
`root`'s natural degree. Exact variables need conversion; unsuffixed
integers can use real context. Domain and nonfinite failures are
diagnostics; underflow may round to zero.

Eligible unary and binary calls (including references) follow sequence
lifting and [array broadcasting](#elementwise-operations-and-broadcasting).
Constants, `math.div`, `math.quantize`, `factor`, `divisors` and `modpow`
do not lift. See [wave sampling](../examples/mathematics/waves.flx) and
[multidimensional mathematics](../examples/mathematics/multidimensional-math.flx).

The checked scalar operations `math.sqrt_checked X`, `math.ln_checked X`,
`math.log_checked BASE X` and `math.exp_checked X` return `r^numerr`.
They use the same kernels and numerical domains as their unchecked
scalar counterparts. A negative square root, invalid logarithm domain
or nonfinite result becomes `range`. Finite underflow may still return
zero. Operand evaluation, cancellation and resource diagnostics remain
fatal. The checked operations do not lift implicitly; for a sequence,
use `@:` to retain each outcome or `@>/` to stop on the first failure.

#### Exact integer functions

| `math` members | Scalar contract |
| --- | --- |
| `gcd X Y`, `lcm X Y` | Take signed integers; return nonnegative exact naturals. Both give zero for (0,0). |
| `fact N`, `choose N K`, `perm N K` | Factorial, binomial coefficient and ordered selections on naturals. `fact 0` is 1; `choose` and `perm` are zero when K > N. |
| `modpow BASE EXP MOD`, `isqrt N`, `fib N` | Modular power, floor square root, and Fibonacci number (F₀=0, F₁=1), all on naturals. Modulus zero is invalid. |
| `prime N`, `factor N`, `divisors N` | Exact primality is Boolean (false for 0 and 1); factors and positive divisors are sorted sequences of naturals. Factors repeat with multiplicity. Zero is invalid for those two sequence operations; at 1 the outputs are `[]` and `[1]`. |

Exact operations do not wrap or return probable answers: exhausted
proof, search or representation budgets give resource diagnostics.

**Reference implementation:** at most 100,000 factors per combinatorial
product; 4,000,000 weighted work units for modular exponentiation or
factor/primality searches. Factor and divisor lists obey collection
limits, with 64 MiB of integer data for divisors. One lifted invocation
shares 4,000,000 work units and 64 MiB of wide results across its cells.
The [host exact-bit policy](implementation.md#runtime-policy) also applies.
See [integer functions](../examples/mathematics/integer-functions.flx).

#### Polynomials

A polynomial is a homogeneous strict numeric sequence or a rank-one dense
array in ascending degree order: `[a b c]` means a + bx + cx². Coefficient
operations ignore trailing zeros and remove them from their results.
The empty sequence and the dense vector of length zero represent zero.
Binary coefficient operations require matching carriers. Coefficients and
evaluation points share one numeric domain; explicitly different domains
must be converted to match.

| Operation | Contract |
| --- | --- |
| `poly.eval CS X` | Evaluate by Horner's rule. A scalar point gives a scalar. A sequence gives a sequence; dense points keep their exact logical shape, including rank zero and empty axes. |
| `poly.add A B`, `poly.sub A B`, `poly.mul A B` | Coefficientwise addition and subtraction or full Cauchy convolution, preserving the coefficient carrier. Natural subtraction retains its usual underflow diagnostic. |
| `poly.deriv CS`, `poly.integ CS` | Differentiate, or integrate with constant zero, preserving the coefficient carrier. Integration of exact inputs returns rational coefficients; real input stays real. |
| `poly.degree CS` | Return the optional natural degree; zero has no degree. |

Each batch visits points in logical order. Within each point, checked
Horner multiplies first and then adds, with no arithmetic reassociation.
The first failing point stops the operation; there is no partial result.
Convolution accumulates ascending coefficient pairs, left index outermost,
from checked zero. Unlike `arr.conv`, it includes all zero-extended
coefficients instead of only complete windows. These operations accept
one polynomial at a time, not a collection of polynomials.

**Reference implementation:** at most the active collection limit for
input coefficients and produced elements, 1,000,000 convolution pairs,
4,000,000 weighted work units and 64 MiB of retained wide output. One
Horner batch shares a work allowance. See
[polynomial operations](../examples/mathematics/polynomial-operations.flx).

#### Bounded numerical methods

All methods return `r^solvererr`, without lifting or running actions.
Callbacks are pure `r -> r`. The closed options record is
`.{ tol:r, max:n }`: positive finite tolerance and positive `max`
(at most 100,000), counting root updates or quadrature samples
independently of evaluation fuel.

| Operation | Contract |
| --- | --- |
| `num.bisect F LO HI OPTS` | Find a root in an ordered sign bracket. Return an exact sampled zero or stop when half the bracket width is within tolerance. |
| `num.newton F DF X OPTS` | Iterate from X using F and its derivative DF. Stop when the absolute residual is within tolerance; a zero derivative prevents an update. |
| `num.integrate F LO HI OPTS` | Adaptive Simpson quadrature with an error estimate. Reversing bounds negates the result; equal bounds give zero without sampling. |
| `num.interp XS YS X` | Linear interpolation on at least two paired real samples. XS must be strictly increasing; X must be inside the sampled interval. |
| `num.diff F X STEP` | Central difference on the actual rounded endpoints X ± STEP. STEP must be positive and yield two distinct points around X. |

`solvererr` distinguishes invalid inputs (`badparams`), invalid sign
brackets (`badbracket`), singular updates (`singular`), nonfinite arithmetic
(`nonfinite`), exhausted bisection/Newton iterations (`noconverge`), and
exhausted quadrature samples or oversized `max` (`budget`). Estimates
are not certificates of a root or error bound. Fatal callback
diagnostics remain fatal. See [root finding](../examples/mathematics/numerical-roots.flx)
and [integration and approximation](../examples/mathematics/integration.flx).

### Linear algebra and complex numbers (Algebra)

Import `lin` for linear algebra and `cx` for complex functions;
neither adds prelude names.

#### Linear algebra

A and B are dense arrays. All elements share a domain t from
`n`, `z`, `q`, `d`, `r`; convert differing explicit types via `:q`
or `:r`. Integers may take their ordinary context. Annotate unresolved
`det`, `solve` and `inv` inputs to determine the output domain.
Rank and dimensions are checked at execution, without broadcasting.

| Operation | Success type and contract |
| --- | --- |
| `lin.eye N` | `array[z]`. Exact identity with natural dimensions N × N. |
| `lin.diag A` | `array[t]`. For a vector, construct a square diagonal matrix with typed zeros off the diagonal. For a matrix, extract the diagonal up to the smaller dimension. |
| `lin.trace A` | `t`. Sum a square matrix's diagonal in index order. Decimal addition preserves the greatest diagonal scale. |
| `lin.norm A`, `lin.frob A` | `r`. Scaled Euclidean norm of a rank-one real vector, or Frobenius norm of a rank-two real matrix, respectively. |
| `lin.det A` | `z` for `n` or `z`, `q` for `q` or `d`, `r` for `r`. Determinant of a square matrix; an exact singular matrix has determinant zero. |
| `lin.rank A` | `n`. Rank of a rectangular matrix. Exact inputs use exact zero tests; real inputs use a relative pivot tolerance. |
| `lin.solve A B` | `array[q]` for exact inputs, `array[r]` for real inputs. For a square A, solve Ax = B. B can be a vector or a matrix with one right-hand side per column and the same number of rows as A. The output keeps B's rank. |
| `lin.inv A` | `array[q]` for exact inputs, `array[r]` for real inputs. Invert a square matrix. |
| `lin.pow A N` | `array[t]`. Raise a square matrix to a natural power by squaring. Power zero returns the identity in the input domain; decimal products and sums use ordinary scale rules. |
| `lin.lu A` | `.{ p:[n], l:array[r], u:array[r] }`. Partial-pivot LU of a nonsingular square real matrix; `l` is unit lower triangular and `u` is upper triangular. The one-based permutation `p` lists original row indices in pivot order, so A with its rows reordered by `p` equals LU up to rounding. Ties keep the first candidate row. |
| `lin.qr A` | `.{ q:array[r], r:array[r] }`. Thin Householder QR of a real m × n matrix. With k = min(m,n), Q is m × k with orthonormal columns and R is upper trapezoidal, k × n. The decomposition also accepts rank-deficient input. |
| `lin.cholesky A` | `array[r]`. Lower triangular L for a symmetric positive-definite real square matrix, with A ≈ LLᵀ. |
| `lin.lstsq TOL A B` | `array[r]`. Solve full-column-rank least squares via Householder QR. A is real m × n with m ≥ n; B is a real vector of length m or a matrix with m rows. The output has n entries or rows and keeps B's rank. TOL is real and strictly between zero and one. |
| `lin.eigvalsh A` | `array[r]`. All eigenvalues of a symmetric real square matrix. |
| `lin.eigh A` | `.{ values:array[r], vectors:array[r] }`. The same spectrum with an eigenvector in each corresponding column. |
| `lin.eigvalsh_range LO HI A` | `array[r]`. Eigenvalues at positions LO through HI in ascending order, inclusive and one-based. |
| `lin.eigh_range LO HI A` | `.{ values:array[r], vectors:array[r] }`. The selected eigenvalues and corresponding eigenvector columns. |
| `lin.eigsh_apply N K F OPTS` | `.{ values:array[r], vectors:array[r], residuals:array[r], iterations:n }`. Approximate candidates from a symmetric linear map; see below. |

Except for `lin.eye`, append `^linerr` to the success type.
`badshape` covers ranks or dimensions; `singular` covers LU, solve or
inverse; `nonposdef` covers symmetry or definiteness. `rankdef` and
`badtol` cover least-squares rank and invalid tolerances. `nonsymmetric`
means a spectrum input is not symmetric; `badrange` means an invalid
spectrum selection or invalid matrix-free counts. `nonfinite` covers a
nonfinite intermediate or output, even when the mathematical answer
fits binary64. `noconverge` covers
an iterative method that does not converge. Host resource failures and
cancellation remain fatal. When both modules are imported, shared bare
constructor names retain their `solvererr` meaning. Use `lin.singular`
or `num.singular` (or import aliases) in expressions and patterns to
identify the type.

Spectrum adds the nullary `lin.nonsymmetric` and `lin.badrange` alternatives
to `linerr` without removing or changing existing constructors. A match
or recovery that listed every previous `linerr` alternative must handle
the new alternatives too, either explicitly or with a catch-all.

Integral determinants use Bareiss elimination. Rational and decimal
determinants, and rank, solve and inverse on exact inputs, use exact
elimination without real fallback. Real rank, LU, solve and inverse
test pivot magnitude divided by the largest absolute input entry
against ε × max(1, rows, columns), where ε is binary64 machine epsilon.
Real determinant tests computed zero pivots, not that tolerance.
Least squares tests the relative QR diagonal against TOL with the same
input scale. Cholesky requires symmetry of stored values and a positive
pivot above the default tolerance relative to its original diagonal.
These approximate tests do not certify exact rank.

The empty square has determinant one and trace zero. Empty matrices
have rank zero; empty vector and zero-volume matrix norms are zero.
Inverse and power preserve an empty square; QR and least squares keep
their specified shapes when a dimension is zero.

See [exact systems and rotations](../examples/mathematics/linear-systems.flx),
[matrix factorizations](../examples/mathematics/matrix-factorizations.flx)
and [least-squares fitting](../examples/mathematics/least-squares.flx).

#### Symmetric real spectra

The four dense operations take a finite real rank-two matrix A with
shape `[m m]`. Nonsquare or wrong-rank inputs return `lin.badshape`.
Symmetry means that each stored entry equals its reflected entry:
the routines neither average the two triangles nor accept approximate
symmetry. Indefinite, singular, zero and repeated-eigenvalue matrices are
valid. Exact inputs are not silently promoted; apply `:r` explicitly
if an approximate spectrum is intended.

A range takes natural LO and HI before A and requires
`1 <= LO <= HI <= m`. The matrix shape is checked before the range,
and an invalid range fails with `lin.badrange` before the symmetry check
and solve. These checks follow ordinary strict evaluation of the operands.
A full result has values of shape `[m]` and, when requested, vectors of
shape `[m m]`. For a selection of k positions the shapes are `[k]`
and `[m k]`. The empty square has a full spectrum of shape `[0]` and
eigenvectors of shape `[0 0]`; no range is valid.

Eigenvalues are approximate, ascending and retain multiplicities.
The eigenvector columns give a numerically orthonormal set; column j
corresponds to value j. Signs are immaterial, and repeated eigenvalues
do not determine a unique basis. Selecting only part of a repeated
eigenspace does not return a basis for the whole eigenspace. Compare
residuals and orthogonality rather than individual vectors, especially
when comparing a full solve with a selected one.

Dense input is reduced to tridiagonal form with orthogonal similarity
transformations. The selected routines solve for the requested
positions on the tridiagonal problem rather than computing a full
eigendecomposition and slicing it. The dense reduction still takes
cubic work and quadratic storage in the matrix order in the worst case. Host limits for
dense elements, tracked memory, work and numerical iterations apply.
For example, the 28 × 28 interior grid of a two-dimensional finite-difference
Hamiltonian has 784 unknowns: even selecting six eigenvalues from its
dense 784 × 784 matrix requires explicitly raised element and work limits
(the default limits are 100,000 elements and 1,000,000 work units).
The spectrum of the discretized matrix is distinct from the continuum
model's spectrum. The [Spectrum oracle](../tests/oracles/spectrum_oracle.py) runs
a smaller coupled Hamiltonian by default; its `--full` mode uses the
28 × 28 grid with larger limits.

**Matrix-free approximation.** `lin.eigsh_apply N K F OPTS` applies the
pure callable F, typed `array[r] -> array[r]`, to real vectors of
length N. F must represent a symmetric linear map. The solver checks
each returned vector's rank and length, not the map's global linearity
or symmetry. The closed options record
`.{ basis:n, max_restarts:n, tolerance:r }` requires:

- `1 <= K <= N`, `min(2,N) <= basis <= min(256,N)`, and
  `max_restarts <= 256`. Invalid counts return `lin.badrange`.
  Zero restarts allows the first attempt for each pair.
- A positive finite `tolerance`; an invalid tolerance returns
  `lin.badtol`. Configuration is validated before F is called.

Bounded restarted Lanczos with reorthogonalization looks for low
candidate Ritz pairs without assembling the matrix. A successful result
has K ascending eigenvalue estimates in `values` (shape `[K]`) and
numerically orthonormal eigenvector columns in `vectors` (shape `[N K]`).
The real `residuals` vector has shape `[K]`; entry j measures the absolute
Euclidean norm of `F(v_j) - lambda_j * v_j`. A pair is accepted only
when that residual divided by `max(1, abs(lambda_j))` is at most
`tolerance`. The natural `iterations` counts applications of F,
including those for residual verification. This test is not a backward-error bound
scaled to the whole operator. Near-null modes of a strongly mixed-scale
operator can therefore fail to converge. Use a suitably small tolerance
when targeting a tiny spectrum.

Residual acceptance does not certify that the returned estimates are
the globally smallest K eigenvalues, exclude an unseen invariant
subspace, or bound the error to a particular indexed eigenvalue. Use
the dense range routines when indexed selection is required. An
incorrectly shaped callback result returns `lin.badshape`; nonfinite
solver arithmetic returns `lin.nonfinite`; failure to obtain K
acceptable pairs within the configured attempts returns
`lin.noconverge`. A fatal diagnostic from F, host quota exhaustion
(including numerical iteration limits), and cancellation remain fatal,
not recoverable `linerr` results. Avoiding the dense matrix does not
exempt the basis, output, work or callback applications from host limits.

#### Batched mathematics with rank cells

`@:[2] lin.det A` preserves the frame of a batch of trailing matrices.
Each cell result in that frame is a Result, for example
`array[z ^ linerr]` for integer matrices. Similarly, `@:[1] stat.mean A`
keeps an Optional for each trailing vector. A zero-width vector is a
present cell with mean `?0`; an empty frame has no cells. To work on a
different axis or group of axes, move them to the end with `arr.axes`
before invoking the rank operation.

Ordinary rank mapping evaluates in logical frame order and never stacks
matrix-valued results. For an explicit batch that should fail at the
first typed error, extract logical cell views, traverse them in the
Result context with `@>/`, and then use `arr.stack` with the declared
cell shape. Traversing an already computed array of Results cannot
undo later callbacks that rank mapping already evaluated. A declared
cell shape determines the stacked output even on an empty frame.

The [batched Flux demo](../examples/mathematics/batched/demo.flx) exercises a
companion module that implements inverse, matrix-RHS solve and thin QR.
Its solve requires identical frames rather than broadcasting them.
The primitive operations always keep their original rank contracts;
these source wrappers do not add a native batched overload.

#### Reusable real linear solvers

For several right-hand sides with the same real matrix, construct a solver
once and apply that ordinary unary function, e.g. `@ solver rhs`. The type of
each factory result is `(array[r] -> array[r]^linerr)^linerr`. The inner result
belongs to that particular solve, not to the original factorization.

| Factory | Construction check and retained factor |
| --- | --- |
| `lin.lu_solver A` | Square nonsingular real matrix; checked partial-pivot LU and its permutation. The solve uses `lin.solve`'s real triangular substitution. |
| `lin.qr_solver TOL A` | Real m × n matrix with m ≥ n and full column rank at 0 < TOL < 1; packed Householder reflectors and R. Subsequent solves minimize the residual in the same sense as `lin.lstsq`, without forming Q. |
| `lin.cholesky_solver A` | Symmetric positive-definite real square matrix; checked lower Cholesky factor. Subsequent solves use L and its transpose. |

Input arrays can be views. A right-hand side is a vector of the input row
count or a rank-two matrix with that many rows and one right-hand side per
column. Output has one entry or row per column of the original matrix and
retains the rank and number of right-hand sides. Empty shapes are permitted
under the same shape rules; higher-rank batch inputs are not folded into
right-hand sides. Exact input requires an explicit conversion to real.

Only checked construction creates the immutable factors. The callable does
not take a public LU/QR record, triangular matrix, or unverified factor
certificate. A same-typed Flux callable remains ordinary code and cannot
enter this private implementation. Aliases share factor storage; each
invocation reserves independent scratch and pays for its own substitutions.
Typed `linerr` values represent numerical/domain failures; cancellation
and resource exhaustion remain fatal at the factory or application that
encounters them. The existing one-shot solvers and inspectable
`lin.lu`, `lin.qr`, and `lin.cholesky` operations are unchanged.

The [retained-factor regressions](../tests/data/factorisatio.rs) check
repeated LU, QR, and Cholesky solves. Use the [benchmark suite](../benchmarks/README.md)
for repeated-solve performance measurements.

#### Complex arithmetic

`cx` is distinct from real `r` and character `c`.
`cx.make REAL IMAGINARY` supplies both components. `:cx X` supplies
a numeric real component and positive zero imaginary component, or
leaves existing complex values unchanged. It accepts scalars, sequences,
and dense arrays, preserving length, rank, and every axis; it does not
recurse into nested collections. For example, `:cx [1z 2z]` gives
`[cx(1, 0) cx(2, 0)]`. There is no literal suffix or implicit promotion. `cx.re Z`, `cx.im Z`,
`cx.abs Z` and `cx.arg Z` return the real part, imaginary part,
magnitude and principal argument (radians) as `r`, respectively. Argument
uses `atan2(im,re)` including signed zeros at the origin. `cx.conj Z`
returns `cx`. These functions use the same one-level direct scalar lifting
as named scalar functions. For example, `cx.make [3r 5r] 4r` pairs each
real component with the same imaginary component, and `cx.abs POINTS`
preserves the collection shape. Their first-class references remain scalar.

The following matrix and vector operations are not scalar lifts. Their
operands must be dense `array[cx]`, with no implicit real promotion or
broadcasting. They each return a result with error type `linerr`.

| Form | Success type and contract |
| --- | --- |
| `cx.dot A B` | `cx`. Hermitian inner product of equally long rank-one vectors: conjugate the left element before each product. |
| `cx.mul A B` | `array[cx]`. Ordinary rank-two matrix product, without conjugating either input. Output shape is the left row count followed by the right column count. |
| `cx.adjoint A` | `array[cx]`. Transpose a rank-two array and conjugate each cell, including flipping the imaginary zero's sign. |

Contractions multiply then add, in ascending order of the shared axis,
starting each sum at `cx.make 0r 0r`. Each multiplication and addition
retains the ordinary scalar rounding and finite-result checks; no
reassociation or fused multiply-add is used. Empty sums give the same
additive identity. The operations return `lin.badshape` for incompatible
ranks or dimensions; a nonfinite contraction intermediate returns
`lin.nonfinite`. Host resource failures and cancellation remain fatal.
Import `lin` to name qualified error constructors in patterns. See
[Hermitian products](../examples/mathematics/hermitian-products.flx).


`+`, `-`, `*`, `/` take two complex operands and return `cx`, with
ordinary one-level lifting over sequences or arrays. Addition and
subtraction round as binary64. Multiplication and division round
each final component once, with exact zero components positive.
Division by complex zero and nonfinite outcomes are fatal. Equality
(including `==`) is componentwise and ignores the sign of zero.
There is no ordering, hashing, satisfaction of real/exact `num`,
or automatic CSV/JSON encoding. See
[complex rotations](../examples/mathematics/complex.flx).

The analytical operations use finite binary64 values and principal branches:

| Form | Result |
| --- | --- |
| `cx.sqrt Z` | Principal square root with nonnegative real part. |
| `cx.root N Z` | Principal root of positive natural degree N; degree one is identity and degree two is `cx.sqrt`. |
| `cx.polar R THETA` | `R cos(THETA) + i R sin(THETA)` for real signed R and angle in radians. |
| `cx.exp Z` | Complex exponential. |
| `cx.ln Z` | Principal logarithm, with imaginary part `cx.arg Z`. |
| `** Z N` | Complex base to a natural power, including identity at exponent zero. |

On the negative real axis, the input imaginary zero's sign selects the
upper or lower side of the cut for roots and logarithm. Logarithm of zero,
zero root degree and nonfinite results are fatal diagnostics. Component
calculations are approximate. Complex powers use checked repeated squaring,
rounding each complex product before the next; resource limits apply and
unrepresentable intermediate products fail. As with other arithmetic,
`**` supports ordinary one-level lifting with a complex base and a natural
exponent. Neither these operations nor power introduce implicit promotion.

### Statistics, probability and inference (Statistica)

Import `stat`, `dist`, `rng`, `reg` or `infer` for the operations below.
Checked distribution, sampling, fitting and inference operations return
`T^staterr` unless noted. The alternatives are `badparams`, `badshape`,
`rankdef`, `undefined`, `range`, `nonfinite` and `noconverge`.
Import `stat` for qualified patterns such as `stat.badparams`; names can
overlap with other numerical errors. Host resource exhaustion stays fatal.

#### Descriptive statistics and ordered series

The following names are in `stat`. Numeric samples are homogeneous
sequences or rank-one dense arrays in logical order. Paired samples and
weights have equal lengths and the same numeric type. Project a checked
table column first. For exact inputs,
quotient-like statistics return `q`; for `r` inputs they return `r`.
Standard deviations, correlations, skew and excess kurtosis are approximate
regardless of input domain. Exact arithmetic does not silently approximate.

| Call (after `stat.`) | Contract |
| --- | --- |
| `mean X`, `median X`, `mad X`, `iqr X` | Optional mean, median, unscaled median absolute deviation and interquartile range |
| `var X`, `sd X`, `cov X Y` | Population variance, standard deviation and covariance, dividing by sample length |
| `vars X`, `sds X`, `covs X Y` | Sample counterparts dividing by length minus one |
| `skew X`, `kurt X` | Population standardized third moment and excess fourth moment |
| `cor X Y`, `spearman X Y` | Pearson correlation and Pearson correlation of average ranks |
| `quantile P X`, `percentile P X` | Linear interpolation at zero-based rank `p*(N-1)` in sorted order; P is in [0,1] or [0,100], respectively |
| `wmean W X`, `wvar W X`, `wquantile P W X` | Weighted mean, population variance, and inverse empirical CDF at P in [0,1] |
| `freq X`, `mode X`, `rank X` | Value/count pairs and tied modes in first-occurrence order; one-based average ranks in input order as `[q]` |
| `histogram N X` | N equal-width `(lo,hi,count)` bins; half-open except the inclusive last bin. A constant sample goes in the final bin; an empty sample gives `[]`. |
| `cumsum X`, `cummean X`, `cumvar X`, `cummin X`, `cummax X` | Prefix sum, mean, population variance, minimum and maximum |
| `center X`, `scale X`, `standardize X`, `normalize X` | Subtract mean; divide by population standard deviation; do both; or scale to [0,1] using the sample extremes |
| `rollsum N X`, `rollmean N X`, `rollvar N X`, `rollmin N X`, `rollmax N X`, `rollcor N X Y` | Complete positive-width windows in input order; `rollcor` returns an optional real per window |
| `lag N X`, `lead N X`, `diff N X` | Shift by N with absent gaps and the same output length, or take current-minus-lagged differences where both values exist |
| `autocov N X`, `autocor N X`, `ewma A X` | Use the global mean and full sample length for autocovariance, normalizing by lag-zero variance for correlation. EWMA starts at the first value and updates by `A*x + (1-A)*previous`, A in [0,1]. |

Minima, maxima and shifts retain the input value domain. Modes and
frequencies support any equality-comparable elements, including text.
Scaling and standardization return optional real sequences;
normalization returns an optional sequence in the quotient domain.
Weighted statistics reject negative weights and skip zeros. A weighted
quantile picks the first positive-weight sorted value whose cumulative
weight reaches P times total weight, including the minimum at P = 0.
The probability/percentage parameter is `q` for exact samples or `r`
for real samples. Invalid probabilities, widths or paired lengths are
fatal; optional statistics give absence for empty, insufficient or
zero-denominator samples. No sample operation silently drops missing values.
See [exact summaries](../examples/statistics/exact-summary.flx).

`stat.cumsum` returns an empty sequence for empty input and a prefix per item
otherwise. Exact inputs produce `[q]`, including inputs of type `[d]`.
For real inputs it sums the exact dyadic values represented by the binary64
inputs and rounds each emitted prefix to `r`. The emitted rounding does not
feed back into the accumulator. For `[1e16r 1r -1e16r]`, the last prefix is
`1r`, whereas the ordered scalar additions in
[`df.cumsum`](#relational-operations) give `0r`. For `[1.20d 2.30d 1.00d]`,
`stat.cumsum` returns `[6/5 7/2 9/2]` in `q` rather than the decimal
prefixes `[1.20 3.50 4.50]`. Select the operation that implements the desired
accumulation and rounding policy.

#### Shared descriptive summary

`stat.describe X` returns a record with fields `count`, `mean`,
`variance`, `sd`, `min`, `max`, `q1`, `median` and `q3`, in
that order. It accepts the same homogeneous numeric sequences and rank-one
dense arrays as `stat.mean`. The count is natural; other fields are Optional.
For exact inputs the numeric fields are rational except for `sd`, which is
real. For real inputs all numeric fields are real. Its variance and standard
deviation use the population convention. Quartiles and median use linear
interpolation at `(count - 1) p` with `p = 1/4, 1/2, 3/4`.

Empty input returns count zero and all other fields absent. A finite nonempty
sample has no absent fields. If a field cannot be represented or a resource
limit is exceeded, the operation fails rather than publishing a partial record.
Exact-domain moments retain checked centered arithmetic. Real moments combine
exact binary64 samples before rounding the emitted values. The ordered fields
reuse one stable ordering of the sample; this does not change the existing
standalone or sliding statistics.

The record can also serve as a [grouped summary](#shared-key-joins-and-grouped-summaries):
`=:/ .desk (stat.describe .exposure) ledger`, for example. Group order and
callback behavior are those of ordinary grouped aggregation.

#### Statistical compatibility operations

The following operations remain available with their existing behavior. The
preferred spellings are not dispatch aliases: changing a call can change its
accepted sample or percentage domain, arithmetic, or resource use.

| Compatibility spelling | Retained contract | Preferred for new code |
| --- | --- | --- |
| `avg`, `stat.avg`, `stats.mean`, `stats.avg` | Mean of an exact numeric sequence, returning `?q` | `stat.mean` |
| `med` | Median of an exact numeric sequence, returning `?q` | `stat.median` |
| `var` | Population variance of an exact numeric sequence, returning `?q` | `stat.var` |
| `sd`, `stats.sd` | Population standard deviation of an exact or real numeric sequence, returning `?r` with the historical computation | `stat.sd` |
| `pct`, `stat.pct`, `stats.pct` | Exact percentage in [0,100] and exact numeric sequence, returning `?q` using linear interpolation at zero-based `(length - 1) * P / 100` | `stat.percentile` |

These operations return absence for empty samples. `statistics` exports the
same compatibility surface as `stats`, not the full `stat` namespace. The
recognized spellings `cor`, `stats.cor` and `statistics.cor` are not
executable. Import `stat` and use `stat.cor` for checked Pearson correlation.

When replacing `pct` on an exact sample, pass the percentage as `q`, e.g.
`stat.percentile (:q 25n) xs`. Do not mechanically replace `sd` if its
historical result is required: for `[10000000000000000r 10000000000000002r]`,
`sd` returns approximately `?1 1.4142135623730951`, while `stat.sd` returns
`?1 1`. The exact dyadic accumulation in `stat.sd` retains information lost by
the historical binary64 calculation.

#### Distributions and random streams

Distribution constructors return an opaque `distribution^staterr`.
The continuous constructors take reals: `normal MEAN SD`,
`uniform LO HI`, `exponential RATE`, `gamma SHAPE SCALE`,
`beta ALPHA BETA`, `t DF`, `chisq DF` and `f DF1 DF2`.
Scale, rate, shape and degrees of freedom are positive; continuous
uniform requires LO < HI. Discrete constructors are `duniform LO HI`
(inclusive signed integer bounds), `bernoulli P`, `binomial N P`
(natural N), `poisson RATE` and `geometric P`. Probability parameters
are real in [0,1]; geometric requires P > 0 and counts trials from 1.
Poisson permits zero rate. Discrete uniform integer magnitudes and
support cardinality, and the binomial trial count, are bounded by
2^53−1.

`dist.pdf D X` returns density, or probability mass for a discrete D;
`dist.cdf D X` returns P(Y ≤ X) and `dist.sf D X` returns P(Y > X).
`dist.quantile D P` takes a real probability in [0,1]; for a discrete
distribution it seeks the smallest support point reaching P (the lower
support endpoint at zero). For otherwise indistinguishable binary64
tails the fixed-width exact tie check is limited to supported cases.
Mean, variance, probabilities and quantiles
return `r^staterr`. A missing moment or singular density is `undefined`;
an endpoint that would be infinite is `range`, since Flux reals are finite.
Quantile searches and iterative tails charge both logical work and the host
numerical iteration limit. Host exhaustion is a diagnostic, not a statistical
result.

The point argument to `dist.pdf`, `dist.cdf`, `dist.sf` and
`dist.quantile` can also be a strict real sequence or dense real array.
A batch decodes one sealed distribution, visits points in logical row-major
order, and preserves the input carrier and shape, including rank zero and
empty axes. It returns a single `[r]^staterr` or `array[r]^staterr`:
the first failing point stops the batch and no partial result is returned.
An empty batch has no failing point. Each calculation receives the same
numerical iteration limit as its scalar counterpart; the batch pays work
for the visits in addition to the calculations. There is no exact-number
coercion or implicit stream materialization.

`rng.seed SEED` creates `rngstate^staterr` from a 64-bit natural.
Version 1 uses fixed-step SplitMix64. It is reproducible with explicit
state, and unsuitable for cryptography. `rng.derive R LABEL` uses a
64-bit natural label without advancing R; streams are not promised to
be disjoint. Draws return a pair of the value and successor state; the
original remains reusable. Only `rng.real R` (uniform on [0,1)) returns
the pair directly rather than as a result.

| Draw | Value component |
| --- | --- |
| `rng.uint R N` | Uniform one-based index from 1 through N |
| `rng.perm R N`, `rng.indices R N K REPLACE` | Permutation of 1 through N, or K sampled one-based indices, with replacement when REPLACE is true |
| `rng.shuffle R X`, `rng.pick R K REPLACE X` | Shuffled sequence, or K sampled input values |
| `rng.bootstrap R N K B` | B with-replacement index samples of size K from 1 through N |
| `rng.sample R D` | Distribution draw via its quantile at a uniform probability strictly between zero and one |
| `rng.samples R D SHAPE` | A dense real array from successive draws, with natural dimensions in SHAPE |

For `rng.samples`, admit shape and result storage before drawing. Draws
and successor state match repeated `rng.sample` calls in row-major order
using the existing version-1 stream. A zero-volume shape returns the exact
starting state; a rank-zero shape draws once. Failure publishes neither
a partial array nor a successor. The original state remains reusable.
No batch draws consult time, I/O or global randomness.

See [distributions and streams](../examples/statistics/distributions-and-streams.flx)
and [strict grids, lazy replay and resampling](../examples/statistics/probability-grids.flx).

#### Regression and inference

`reg.ols X Y TOL`, `reg.multiple X Y TOL` and
`reg.wls X Y W TOL` take a real design matrix and real response vector,
with an additional real weight vector for WLS. They use QR with relative
rank tolerance TOL strictly between zero and one. Include an intercept
column explicitly if needed. `reg.simple X Y TOL` instead uses a vector
predictor and adds an intercept. Weights are nonnegative; rows with zero
weight do not contribute to the fit or residual degrees of freedom.
The design must have full column rank. The success row has real arrays
`coef`, `fit`, `resid`; natural `rank` and `df`; real `rss`;
optional real `r2` and optional real array `se`. R² is absent for zero
total variation, and standard errors are absent for zero residual degrees
of freedom. `reg.olswith TOL X Y` uses the same fit with configuration
first. See [regression](../examples/statistics/regression.flx).

Inference takes explicit real sequences. `infer.meanciwith LEVEL X`
and `infer.meanci X LEVEL` compute the same Student-t mean interval;
LEVEL is strictly between zero and one.
`infer.ttest X MEAN ALT`, `infer.welch X Y ALT`,
`infer.paired X Y ALT` and `infer.corr X Y ALT` return records
`.{ stat:r, p:r, df:r }` as results. ALT is signed integer −1 (lower), 0
(two-sided) or 1 (upper). The paired test uses X−Y; the correlation test
uses Pearson's t statistic. `infer.chisq OBSERVED EXPECTED` is an upper-tail
goodness-of-fit test. Expected counts are positive, observed counts
nonnegative, and totals must agree within 1e-12 relative.

`infer.bootstrap R B LEVEL F X` calls `F:[r]->r` once for each of B
with-replacement replicates of the nonempty sample X, in stream order.
It returns `((lo,hi),rngstate)^staterr` using the two percentile bounds.
Callbacks stay checked and pure; a fatal callback error is not caught
as a statistical result. See [inference](../examples/statistics/inference.flx).

### Numerical execution inspection

`flux plan FILE` checks the file without running it, listing numerical
HIR dependencies, candidate operations and materialization boundaries.
Shapes, layouts and final eligibility are determined at runtime. See
[numerical plans](../examples/mathematics/numerical-plans.flx) and
[reference execution](implementation.md#runtime-policy).

### Lazy sequences and bounded batches (Fluxus)

Import `stream`. A `stream[a]` is an immutable typed plan, not a list,
table, query or suspended action. A terminal operation starts a fresh
traversal. Plan construction checks operands and limits but does not pull
items, call callbacks or perform I/O.

| Operation | Contract |
| --- | --- |
| `stream.from XS` | Share an already evaluated sequence `[a]`. |
| `stream.range START COUNT` | Yield COUNT successive naturals beginning at START. Compute and check each exact value only on demand. |
| `stream.unfold SEED STEP` | Pull from a function of type `s -> ?(a,s)`. Each present pair gives the next item and state; absence ends the stream. |
| `stream.iterate F SEED` | An open stream starting with SEED. The first pull does not call `F:a -> a`; every later pull calls it once on the previous element. |
| `stream.repeat X` | An open stream yielding the already evaluated X on every pull. |
| `stream.map F S`, `@: F S` | Map a unary function in pull order. Both use the same checked lazy plan, including first-class references with a stream operand. |
| `stream.filter P S`, `?: P S` | Keep only items with a true predicate. |
| `stream.take N S`, `[: N S` | Yield at most N items; zero never pulls. A limit prevents evaluation of an unrequested suffix, unlike the eager semantics of `query.limit`. |
| `stream.drop N S`, `:] N S` | Lazily discard the first N items or end if the source is exhausted. The discarded prefix still incurs its upstream work and can fail. |
| `stream.takewhile P S` | Yield items up to the first false result of `P:a -> b`. Inspect and discard that item, then stop pulling from upstream. An earlier downstream limit may prevent reaching it. |
| `stream.scan F SEED S`, `\: F SEED S` | Yield SEED without pulling upstream, then give one new accumulator per demanded item using `F:s -> a -> s`. An empty source still emits the seed. |
| `stream.zip A B` | Pull left, then right, yielding a pair until one side ends. If right ends first, the already pulled left item is discarded; its work and failures remain observable. Left exhaustion does not probe right. |
| `stream.concat A B`, `+: A B` | Drain the left stream before opening the right. |
| `stream.interleave A B` | Alternate left then right; once one side ends, drain the other. A pull may still be unproductive or exhaust work on its chosen side. |
| `stream.window N S` | Yield full, overlapping, unit-stride sequences of width N, without padding or a trailing partial window. N must be positive and within the element limit. |
| `stream.batch N S` | Yield consecutive sequences of at most N items. N must be positive and within the collection element limit. Emit a final nonempty partial batch. |
| `stream.foldwith F SEED S`, `/: F SEED S` | Fold incrementally with a curried callback `acc -> a -> acc`, in upstream order. Callback-first order matches `/:` and `arr.fold AXIS F SEED A`. |
| `stream.fold SEED F S` | The same stream fold with the original seed-first operand order. |
| `stream.collect S`, `:[] S` | Materialize as `[a]`, subject to the configured element and memory limits. |

`:[] A` over a checked dense array uses `arr.ravel`: it returns a strict
sequence in logical row-major order, including for strided views. Both
`:[]` forms select their existing kernel from the checked operand type;
no sequence, table or query is implicitly converted. Use `: []` for a
delimiter followed by an empty sequence.

With a checked stream source, `@[] N F S` maps F over full windows and
`@][ N F S` maps F over batches, including any final nonempty partial
batch. Both construct the same two lazy stages as the named width operation
followed by `stream.map`; neither executes the callback at plan construction.
In both forms, use `.` to retain the neighborhood as a sequence.

A window asks its immediate upstream for exactly N items on its first
successful pull and one item per later window. A short source yields no
windows. `take 0n` downstream makes no upstream requests and does not
allocate the ring. Each cursor grows a tracked ring up to its admitted
width and gives each window its own immutable slots; those slots and the
copy work count against the runtime limits. Replaying a plan opens a
new ring and leaves earlier snapshots unchanged.

A callback may return an action as an ordinary value; stream execution does
not force it. Streams are opaque to printing, comparison and hashing. The
stage limit is 128 transformations or composition edges on any path,
including the path through a demanded dependent generator. An immutable
plan admits at most 4,096 expanded source and stage occurrences; shared
plans count once per pull position, not once per alias. A dynamically
returned child has its own static occurrence bound and must also fit the
remaining combined path depth. At runtime the graph permits at most 4,096
cursor rows and reuses retired slots; an exhausted generator does not
consume a permanent slot. Each occurrence has fresh cursor state on every
terminal run, and unused branches do not open.
Composition does not prefetch or use length hints to reorder pulls. Work (including rejected
items), exact sizes, tracked memory, live frames and cancellation stay
under the ordinary runtime policy. A streaming fold may visit more items
than may be materialized at once. Bound `iterate`, `repeat`, and an open
`unfold` with a downstream finite demand (such as `take`) or a stopping
predicate known to become false. `drop` by itself does not bound an open
stream. A first false `takewhile` closes the upstream cursor: a batch
after it can still flush a partial group, but earlier unrequested items
are not pulled. Downstream limits also suppress unrequested scan seeds.

See [lazy sequences](../examples/basics/lazy-sequences.flx) and
[composed streams](../examples/basics/stream-composition.flx). File-backed
sources are not a part of the pure stream API. `arrow.fold` and
`arrow.fold_until` are separate effectful IPC stream folds. Incremental
CSV and Parquet scans and out-of-core relational operators are not provided
here.

### Operand-order compatibility

Configuration and callbacks precede their data in the role-aligned
forms `reg.olswith TOL X Y`, `infer.meanciwith LEVEL X` and
`stream.foldwith F SEED S`. Existing names keep their original order
and first-class signatures; neither spelling tries the other order.
The mathematical order of operations such as subtraction and
`lin.lstsq TOL A B` is unchanged.

When changing spellings, only rearrange already evaluated bindings.
If operands can execute work, raise diagnostics, or construct
captures, preserve their original evaluation order with local bindings.
For example, to migrate `stream.fold SEED_EXPR CALLBACK_EXPR SOURCE_EXPR`
without moving their evaluation:

```text
result := =>
    seed := SEED_EXPR
    callback := CALLBACK_EXPR
    source := SOURCE_EXPR
    stream.foldwith callback seed source
```

The same method applies to regression (bind X, Y, then TOL) and the
mean interval (bind X, then LEVEL). A callable passed as a value should
either keep its original spelling or update its annotation and callers
together.

### Deferred queries and table analytics

`query.from TABLE` captures a typed immutable table as `query[Row]`.
`query.select F Q`, `query.filter F Q`, `query.sort F DESC Q`,
`query.limit N Q`, and `query.distinct Q` build stages without running
callbacks. With a checked query operand, `?: F Q` builds the same
deferred filter, and `>: F Q` and `<: F Q` build ascending and descending
sorts. DESC is Boolean and sort is stable in either spelling.
`query.join`, `query.left`,
`query.semi` and `query.anti` take two key functions followed by two plans.
`query.aggregate KEY SUMMARY Q` follows `df.agg`'s curried callback
contract. `query.window F Q` attaches one value per original row as a
positional pair, calling F on the whole table; `query.reshape F Q` defers
a whole-table transformation with a statically checked result schema.

`query.run Q` and `#: Q` materialize the same checked plan as a table;
`#:` on row sequences or records of columns still constructs a table. `query.profile Q` (also `df.profile`)
does the same once and returns `plan`, `rows`, logical `work` and `table`.
`query.explain Q` (also `df.explain`) describes the logical plan without
running it. A limit cannot hide an upstream failure. Existing eager operations
stay eager.

`df.right LF RF L R` returns positional pairs with an optional left value,
in right order and then left match order. `df.full` makes both sides
optional, emits left rows with matches in right order, and appends unmatched
right rows. Equijoins support structural composite keys; absent keys match
absent keys. These keyed joins evaluate right keys before left keys.
`df.cross L R` is left-major and checks output size before allocation.
`df.asof LF RF DIR TOL L R` requires nondecreasing homogeneous numeric
keys. DIR is −1 (backward), 0 (nearest), or 1 (forward); TOL is an optional
nonnegative inclusive distance in the key domain. Backward picks the last
eligible duplicate, forward the first; nearest ties choose backward. Optional
right matches follow left order. See [resampling](../examples/tables/resampling.flx).

Native grouped operations return `key` and `value` in first-appearance order.
`df.countby KEY TABLE` counts rows; other reducers take a value selector
between KEY and TABLE: `ndistinctby`, `sumby`, `prodby`, `meanby`,
`medianby`, `quantileby`, `varby`, `sdby`, `minby`, `maxby`, `firstby`,
`lastby`, `allby`, `anyby`, `covby`, and `corby`. `quantileby` takes
probability first; `covby` and `corby` take two value selectors. Statistical
summaries follow `stat`'s exactness, optional and population contracts. Keys
run before value selectors; a group's values are read in source order, first
selector before second for each bivariate pair.

`df.rownum`, `df.rank` and `df.denserank` take partition and order
functions followed by TABLE. Positions start at one and only rank leaves
gaps for ties. `df.lag` and `df.lead` also take a leading count and a value
selector after the order function; elements beyond their partition are
absent. `df.cumsum` takes partition, order and value functions. It uses
ordinary scalar addition from zero in stable order within each partition,
preserves the value's numeric domain (including decimal scale), and returns
`[]` on an empty table. For reals, rounding at each addition affects the
next step; use [`stat.cumsum`](#descriptive-statistics-and-ordered-series) on
an ordered sample to accumulate exact real input values before rounding each
emitted prefix. `df.rollmean` also takes a leading positive width and returns
absence before a complete trailing window. All outputs are sequences in
original row order, suitable for `df.extend`. Ordering is stable; absent order keys sort before present
keys without flattening nested optionals. See
[deferred observations](../examples/tables/deferred-observations.flx).

`df.explode F TABLE` expands each sequence returned by F into pairs with the
original row. `df.unpivot F TABLE` takes a sequence of name/value pairs per
row and emits positional triples of original row, name and value.
`df.pivot KEY LABEL VALUE TABLE` emits one row per key with a typed
dictionary `cells`. LABEL returns text; duplicate key/label pairs are errors
and unobserved labels are absent on lookup. `df.schema T` lists ordered
names and type spellings. `df.describe T` adds row and missing counts and
an optional numeric mean displayed as text for heterogeneous columns.

### Arrow IPC and Parquet

Import `arrow` or `parquet` for `read PATH` or `write PATH TABLE`.
Reads require a contextual `!(#Row^dataerr)` with a closed nonempty named
schema. Writes return `!(()^dataerr)` and publish only complete files
without replacing existing destinations. Construction performs no I/O.

Supported wire formats are uncompressed little-endian Arrow IPC files or
streams (file output) and uncompressed Parquet with plain/RLE pages and no
dictionary. The portable scalar mapping is Boolean, signed/unsigned 64-bit
for z/n, finite binary64, UTF-8 text and single-scalar characters. Lists,
named structural records and nested validity preserve absence independently.
Supported dense arrays use explicit dimensions and row-major cells. Wide
integers, rationals, decimals and other unrepresentable data return typed
failures. There is no silent narrowing. Checked format/batch limits apply
in addition to [host budgets](implementation.md#runtime-policy).
Ordinary reads buffer a bounded wire snapshot. `arrow.fold PATH SEED F`
is a separate suspended action for an IPC **stream**: each checked batch
is passed to a pure curried accumulator F of type `A->#Row->A`, and the
action returns `!(A^dataerr)`. F runs once per nonempty batch in source
order. It can project/filter batches or update a bounded aggregate;
the action does not buffer the whole wire stream. A callback failure
stops the fold at that batch.

`arrow.fold_until PATH SEED F` uses the same stream decoder and returns
`!(A^dataerr)`, but F has type `A->#Row->(A,b)`. The callback runs
once per nonempty batch in source order, after that batch's wire frame
and values have been admitted and decoded. It returns the next accumulator
and a continuation flag: true requests the next batch, while false
keeps the updated accumulator and immediately closes the host reader.
The unread suffix, including any later frame or terminator, is not read
or validated. The current frame and the opening size limit still apply.
If no nonempty batch is present, the fold returns the seed after normal
end-of-stream validation. Each explicit execution reopens the input and
starts again at the original seed; construction opens nothing, and no
reader escapes as a Flux value. Demanded format/I/O errors remain typed
`dataerr`; callback faults, resource exhaustion and cancellation remain
fatal, not early successes.

There is no general external query scan, Parquet stream folding or
out-of-core sorting/join.

### CSV

`csv.read PATH` constructs `!([[s]]^csverr)`, or `!(#row^csverr)`
in a supported closed named table context. `csv.write PATH TABLE`
constructs `!(()^csverr)` for supported named columns. Aliases:
`io.read_csv`, `io.write_csv`.

`csv.decode TEXT` decodes a string to `#row^csverr`; a closed named
table success type is required from context. `csv.encode TABLE` encodes
a supported named table to `s^csverr`. Neither operation accesses the
host or draws on the external I/O byte budgets. They share the file
codec's fixed 1 MiB and 100,000-cell wire limits and its exact scalar
rules. In-memory byte-size overflow and encoder cell-count overflow
return `header` with a size diagnostic. Runtime collection, memory, work,
and exact-bit limits and cancellation remain fatal.

```flux
<< "csv"

observation ::
    site  : s
    value : q
decoded : #observation^csverr := csv.decode "site,value\nfen,17/6\n"
```

Raw reads do not validate a typed header. Typed reads validate structure
and header before converting in source-record and schema field order;
input columns may be reordered. A valid header without rows is allowed.
Blank optional cells are absent, malformed nonblank cells are errors.
Wide integers and rationals stay exact and decimal scale survives.
Writes use schema order and do not clobber.

| `csverr` alternative | Payload |
|---|---|
| `fileerr ioerr` | File or encoding failure |
| `header s` | Header or schema validation detail |
| `duplicate s`, `absent s` | Duplicate or required missing column name |
| `cellerr n s s` | Logical record number, field name, decoded text before conversion |
| `rowerr n` | Malformed logical record number |

Logical record numbers are one-based, count the header when present and
ignore quoted newlines. See [typed CSV](../examples/io/csv-typed.flx).

### Optionals and results

`?0` needs optional context and constructs absence. `?1 VALUE` constructs
presence; `?+ VALUE` tests it; `?! VALUE` extracts it or fails fatally.
These are scalar; map over nullable sequences explicitly.

`^1 VALUE` constructs a success of type `a^e`; `^0 ERROR` constructs a
failure of the same type. Supply a result type or other context to resolve
the unused branch. `^+` tests success and is also available as `res.ok`.
Unlike `^:`, constructing `^0` does not transfer control to a fallible
boundary. Use `**` for arithmetic power. Legacy compact power starting
with `^0`, `^1` or `^+` needs whitespace after the caret, since those forms
now name result operations.

`@:` selects optional or result map from checked types; `@>>`
likewise selects bind. Map preserves the context, error type and
original failure provenance, leaving callback contexts nested.

| Operation | Type |
|---|---|
| `opt.map F VALUE` | `(a->b) ?a -> ?b` |
| `opt.bind F VALUE` | `(a->?b) ?a -> ?b` |
| `opt.ap MF MX` | `?(a->b) ?a -> ?b` |
| `opt.collect VALUES` | `[?a] -> ?[a]` |
| `opt.traverse F XS` | `(a->?b) [a] -> ?[b]` |
| `opt.or_else DEFERRED VALUE` | `(()->?a) ?a -> ?a` |
| `opt.filter PRED VALUE` | `(a->b) ?a -> ?a`, where `b` is Boolean |
| `opt.fold ABSENT PRESENT VALUE` | `(()->v) (a->v) ?a -> v` |
| `opt.join VALUE` | `?(?a) -> ?a` |
| `opt.zip MX MY` | `?a ?b -> ?(a,b)` |
| `opt.guard BOOL` | `b -> ?()` |
| `opt.result ERROR VALUE` | `e ?a -> a^e` |
| `res.map F RESULT` | `(a->b) (a^e) -> b^e` |
| `res.bind F RESULT` | `(a->b^e) (a^e) -> b^e` |
| `res.maperr F RESULT` | `(e->f) (a^e) -> a^f` |
| `res.collect RESULTS` | `[a^e] -> [a]^e` |
| `res.ap MF MX` | `((a->b)^e) (a^e) -> b^e` |
| `res.traverse F XS` | `(a->(b^e)) [a] -> [b]^e` |
| `res.bimap F G RESULT` | `(a->b) (e->f) (a^e) -> b^f` |
| `res.partition RESULTS` | `[a^e] -> ([a],[e])` |
| `res.ok RESULT`, `res.optional RESULT` | `(a^e) -> b`, `(a^e) -> ?a` respectively |

Optional map, bind and filter call their callback only on presence; bind
adds no wrapper. `opt.or_else` returns a present optional unchanged or
calls DEFERRED once with unit on absence. `opt.fold` invokes only the
chosen callback: ABSENT receives unit, PRESENT receives the payload.
The callback *expressions* are still evaluated strictly, in written
order. Put delayed work inside a callback's body, not in its
construction. Neither operation forces a returned action.

`opt.join` removes one optional layer, equivalently optional bind with
identity. `opt.zip` pairs the payloads when both are present; it does not
defer either operand. `opt.guard` returns present unit for true and
absence for false. `opt.result` evaluates ERROR normally and uses it on
absence.
Result maps run on their matching branch; `res.maperr` keeps provenance.
`res.bind` returns the callback result on success or the existing failure
unchanged. The input and callback results must share an error type.
`res.collect` preserves success order or returns the first failure of an
already evaluated sequence. Partition returns plain payloads in
relative order on each side. `res.optional` drops failures and their
provenance. None executes actions.

Apply invokes the function once only when both inputs succeed or are
present; result apply keeps the function's failure if both inputs fail.
Traverse calls its callback left to right, stopping at the first absence
or failure. Collect receives already evaluated values. Empty traversal
and collect succeed with an empty sequence; bimap invokes only the
selected branch and preserves the original provenance for mapped failures.

### Actions and sequence composition

`@: F ACTION` selects `act.map`: forcing the new suspension runs the
source followed by the callback.

| Operation | Type |
|---|---|
| `act.pure V` | `a -> !a` |
| `act.map F A` | `(a->b) !a -> !b` |
| `act.ap AF AX` | `!(a->b) !a -> !b` |
| `act.bind F A` | `(a->!b) !a -> !b` |
| `act.collect AS` | `[!a] -> ![a]` |
| `act.traverse F XS` | `(a->!b) [a] -> ![b]` |
| `act.map_result F A` | `(a->b) !(a^e) -> !(b^e)` |
| `act.bind_result F A` | `(a->!(b^e)) !(a^e) -> !(b^e)` |
| `act.traverse_result F XS` | `(a->!(b^e)) [a] -> !([b]^e)` |
| `act.ap_result AF AX` | `!((a->b)^e) !(a^e) -> !(b^e)` |
| `act.collect_result AS` | `[!(a^e)] -> !([a]^e)` |
| `act.map_optional F A` | `(a->b) !(?a) -> !(?b)` |
| `act.bind_optional F A` | `(a->!(?b)) !(?a) -> !(?b)` |
| `act.ap_optional AF AX` | `!(?(a->b)) !(?a) -> !(?b)` |
| `act.traverse_optional F XS` | `(a->!(?b)) [a] -> !(?[b])` |
| `act.collect_optional AS` | `[!(?a)] -> !(?[a])` |
| `seq.ap FS XS` | `[a->b] [a] -> [b]` |
| `seq.bind F XS` | `(a->[b]) [a] -> [b]` |
| `seq.collect XSS` | `[[a]] -> [[a]]` |
| `seq.traverse F XS` | `(a->[b]) [a] -> [[b]]` |

Ordinary arguments are evaluated strictly when constructing an action.
Execution of `act.ap` runs its function action, then its argument
action, then the function. Bind runs its source and then the action
returned by the callback. Collect runs actions left to right; traverse
interleaves each callback with execution of the action it returns.
Executing a suspension again repeats its computation. Map, apply and
bind never unwrap ordinary optionals or results or force additional
action layers implicitly.

Sequence apply is a Cartesian, function-major operation, not zip.
Sequence bind concatenates the callback's sequences from left to right.
These operations do not execute actions stored as values. See the
[context example](../examples/tacit/contexts.flx).

Sequence collect takes one alternative from each input sequence.
Rows follow lexicographic **input order**, with the final dimension
varying fastest: `@// [[1z 2z] [3z 4z]]` yields
`[[1 3] [1 4] [2 3] [2 4]]`. Repeated alternatives remain distinct.
Zero dimensions produce `[[]]`; an empty dimension produces `[]`.
Collect does not skip evaluation of expressions that build its input.

Sequence traverse obtains the dimensions by invoking F once per input,
left to right, and does not invoke F after the first empty dimension.
It preserves fatal errors from reached callbacks and never executes or
unwraps alternatives. After gathering nonempty choices, it verifies
the final combination count and row width and admits work and memory
for all output slots before expansion. An empty choice thus annihilates
the product even if the earlier dimensions alone would exceed the
output cardinality limit; callback and staging limits still apply.

#### Derived contextual operations

| Operation | Type |
|---|---|
| `res.join R` | `((a^e)^e) -> a^e` |
| `seq.join XS` | `[[a]] -> [a]` |
| `act.join A` | `!(!a) -> !a` |
| `opt.lift2 F L R` | `(a->b->c) ?a ?b -> ?c` |
| `res.lift2 F L R` | `(a->b->c) (a^e) (b^e) -> c^e` |
| `seq.lift2 F L R` | `(a->b->c) [a] [b] -> [c]` |
| `act.lift2 F L R` | `(a->b->c) !a !b -> !c` |

Join removes exactly one layer, like binding the identity. Result join
returns the outer failure unchanged if present, otherwise the inner result
unchanged. Sequence join concatenates in order. Action join builds a
suspension; forcing runs its outer action and then the action it returns.

Lift2 uses a curried binary callback. After evaluating all three operands
normally, it maps the first application over the left context, then
applicatively applies the resulting functions to the right context. An
absent or failed left context skips the callback; if the left succeeded,
its callback stage runs before inspecting the right context, even when the
right is absent or failed. Left Result failures take precedence over right
failures. Sequence lift2 applies all left callback stages first, then
returns the Cartesian result in left-major order (not zip). Action lift2
defers both stages: on every force it runs the left action, the first
callback stage, the right action, then the final callback stage. None of
these operations unwraps an additional context returned by the callback.

Canonical application `@::N F X1 … XN` generalizes this construction:
attach a decimal operand count from 2 through 63 to `@::`. The separately
written curried callback occupies one slot in the lowered invocation
bundle, so lifting has room for at most 63 contexts within the 64-operand
width. This is distinct from the callable arity ceiling of 64. Evaluate the callback expression and all
context operands once, from left to right, before invoking any callback.
The checked lift maps the first callback application and performs each
remaining applicative application in source order, selecting one
applicative context and retaining its fixed parameters. In particular,
a Sequence lift is left-major Cartesian application, not zip. Action
lift remains suspended, and Result failures maintain their provenance.

#### Fallible and optional action composition

Ordinary action bind (including `@>>`) passes the whole payload.
Ordinary action traversal (including `@>/`) over result-producing
actions produces `![b^e]`; typed failures do not skip later actions.
Use qualified operations to stop at an inner typed failure:

- **`act.map_result F A`** runs A when forced. It returns an original
  error unchanged or maps F over the successful payload, wrapping F's
  return value in success without unwrapping or forcing it.
- **`act.bind_result F A`** runs A when forced. On success it calls F
  with the successful payload, runs the action F returns, and returns
  that action's result. On failure it returns the original error and
  provenance without calling F.
- **`act.traverse_result F XS`** calls F for each input in order, running
  each returned action before calling F for the next input. It returns
  the first typed failure with its provenance and skips all later
  callbacks and actions. On success it returns a result containing the
  ordered sequence of payloads; empty input yields a successful empty
  sequence without calling F. Like ordinary action traversal, it checks the
  collection limit and reserves output capacity for the input length when
  forced, before invoking any callback.

- **`act.ap_result AF AX`** forces the function action first and
  runs the argument action only on success. Applies the function once
  when both succeed; otherwise returns the first typed failure unchanged.
- **`act.collect_result AS`** forces already constructed actions in
  order and stops at the first typed failure. Constructing the input
  sequence is still strict, not deferred by collection.
- **`act.map_optional`, `act.bind_optional`, `act.ap_optional`,
  `act.traverse_optional`, `act.collect_optional`** use the same
  ordering, but stop at the first absence. On successful traversal or
  collection they return a present sequence, including a present empty
  sequence for empty input. A mapped callback's optional or action
  remains payload data. These operations do not change ordinary action
  apply, bind or traversal over nested optionals.

Both composed collection forms admit their output capacity before
running any action. Unreached callbacks and action bodies do not run.

These suspensions follow the ordinary construction and replay rules;
fatal diagnostics remain outside results. A bind chain uses one error
type; convert different errors explicitly. See
[fallible action pipelines](../examples/io/fallible-action-pipelines.flx) and
[optional action pipelines](../examples/io/optional-action-pipelines.flx).

#### Explicit composed-action types

Canonical `!<a^e>` and `!<?a>` denote the explicit composed
contexts `actres[e,a]` and `actopt[a]`. They are distinct from ordinary
`!(a^e)` and `!(?a)`. Prefix `!<` wraps an ordinary suspension with
the corresponding composed context and prefix `!>` exposes the underlying
ordinary suspension. Neither executes anything. Import `"actres"` or
`"actopt"` to use their qualified operations. Ordinary suspended types never
automatically gain the short-circuiting rules of a composed context.

Inside an action block, `! wrapped` explicitly forces a composed
suspension and returns the corresponding Result or Optional outcome. It
does not force any nested payload. Canonical `!>` is solely a pure
conversion, never the old I/O operation.

| Boundary | Result action | Optional action |
|---|---|---|
| Wrap an existing suspension | `actres.wrap : !(a^e) -> actres[e,a]` | `actopt.wrap : !(?a) -> actopt[a]` |
| Expose the original suspension | `actres.unwrap : actres[e,a] -> !(a^e)` | `actopt.unwrap : actopt[a] -> !(?a)` |
| Lift a plain suspension | `actres.lift : !a -> actres[e,a]` | `actopt.lift : !a -> actopt[a]` |
| Suspend an existing outcome | `actres.from_result : (a^e) -> actres[e,a]` | `actopt.from_optional : ?a -> actopt[a]` |

`wrap` and `unwrap` share the underlying suspension. They change the
context recognised by checked operators, not what the suspension does
on its own when explicitly run. `lift` yields a success or a present
value when the source is forced. `from_result` preserves an original
failure and its provenance. `from_optional` preserves absence.
`actres.recover` runs its handler only on typed failure, passing the
failure payload and allowing a different error type in the returned
context. `actopt.recover` runs its handler with unit only on absence.
In either case the handler returns another composed action, which is
run as part of the same force. Neither catches cancellation, resource
exhaustion, or other fatal diagnostics.

`@1`, `@:`, `@::`, `@>>`, `@>.`, `@>/`, and `@//`
select the composed operations only for these explicit types, with
the same ordering as the corresponding qualified `act.*_result`
or `act.*_optional` operations. In a Result chain, operations other
than explicit recovery require one common fixed error type.
Both nominal types supply built-in constructor evidence for generic
`functor`, `applicative` and `monad` code. `actres` uses its second
parameter as the payload and fixes its first parameter throughout an
instantiation. This does not enable arbitrary partial type application.
For Optional or Result source structure, absence or source failure is
preserved as payload data without running a callback. Failure or absence
in the *composed effect itself* still short-circuits. Raw qualified
`act.*_result` and `act.*_optional` traversal remains sequence-only.
Monadic collection and traversal of a sequence reserve output
storage before running callbacks or actions. See
[composed actions](../examples/io/composed-actions.flx) for a runnable example.

### Attached applicative lifting

An attached `@` lifts a lexically known callable without changing its
arity: `f@` for unary mapping, or `+@`, `*@`, and named N-ary
callables for checked ordered applicative lifting. Use the derivative
directly, tacitly, or as a value with `&`. Separating `@` from the
callable keeps the ordinary application operator; the lifting suffix
itself ends at a delimiter or before the next separated operand.

```flux
square => * . .
squares := square@ [2z 3z]
add_contexts : ?z -> ?z -> ?z => +@
total := add_contexts (?1 2z) (?1 3z)
```

The same rules as `@:` and `@::N` apply. Sequence application is
left-major Cartesian application, not zip; failure or absence is
preserved according to the checked context. An action remains
suspended until explicitly forced. Lifting is not bind, never
unwraps an inner context, and does not infer arity from a function
value's type.

### Contextual comprehensions

In canonical source, `context[PROJECTION ; NAME : SOURCE, ...]` is
an explicit contextual comprehension. A lexical binding named
`context` keeps its ordinary meaning. The first qualifier and any
subsequent generator use `NAME : SOURCE`; use `NAME := EXPR` for a
pure local binding. A generator or binding sees earlier names, and
the projection sees all of them.

Each generator lowers to checked contextual bind (`@>>`), and the
projection is introduced into that context with `@1`. A generator or
expected type must determine the checked context; there is no default
context. The generators share the same context and fixed parameters,
including a Result's error type. For example:

```flux
total := context[+ x y ; x: ?1 2z, y: ?1 (+ x 3z)]
```

This yields `?1 7`. A guard or postselection is not supported: express
rejection explicitly in the chosen context. The first source expression
is evaluated before binding; later qualifiers and the projection run
only when their continuations are reached. Absence and Result failure
skip later continuations, and Sequence bind retains source order.
An Action comprehension does not implicitly execute its source action;
forcing it runs that action and its continuations in order on each force.
An inner Result is an Action payload, not an implicit short circuit.

### Contextual calculus

`_M_` is schematic notation for one statically checked context,
not a reserved spelling. In a Flux signature, write `~m[~a]` for an
abstract unary constructor applied to a payload.

```text
pure : a -> _M_ a                               @1
map  : (a -> b) -> _M_ a -> _M_ b                 @:
apply: _M_ (a -> b) -> _M_ a -> _M_ b             @::
bind : (a -> _M_ b) -> _M_ a -> _M_ b             @>>
compose : (b -> _M_ c) -> (a -> _M_ b) -> (a -> _M_ c)  @>.
collect : T[_M_ a] -> _M_ T[a]                   @//
traverse : (a -> _M_ b) -> T[a] -> _M_ T[b]       @>/
```

`@1 X` injects a strictly evaluated value into the expected optional,
result, action, sequence or an explicit composed-action type. For the
first four contexts it specializes before execution to
`?1 X`, `^1 X`, `act.pure X` or the singleton `[X]` respectively.
It never chooses the context from the operand. An unconstrained call or
reference is ambiguous; annotate the expected result (or the return
type of a function reference). The result context fixes the error type,
and action injection constructs a suspension without forcing its payload.

```flux
optional : ?z := @1 5z
outcome : z^s := @1 5z
pending : !z := @1 5z
singleton : [z] := @1 5z
inject : z -> ?z := &@1
wrap : z -> ?z => @1 .
```

Apply and bind support the same contexts. Result bind fixes the
error type. Map keeps callback results nested; bind uses the returned
context. In a tacit body, `@>> G F` applies F to the input before binding G.
Map also supports other collections.

#### Ordered structural traversal

`T` is the checked source structure, independently of the target
effect `_M_`. Native structural sources are Sequence, Optional and
Result with a fixed error type. A nominal type can supply the source
role through its registered Traversable method. A concrete dense array
can also be the source under the limits below. The target effect can
be Optional, Result, Sequence, Action, `actres[e,a]`, `actopt[a]`, or an
[explicit sealed carrier](#nominal-ordered-traversal-effects). These
operations keep the source structure and transform its selected payloads.
The raw qualified `act.*_result` and `act.*_optional`
traversal and collection operations remain sequence-only.

- A present optional traverses its sole payload.
- A successful structural Result traverses its sole success payload.
  Its error type is preserved and can differ from the target Result's
  error type. A failure from a visited callback belongs to the target.
- An absent optional or failed structural Result has no payload to visit.
  Its original empty structure is injected as a successful target value,
  with its failure provenance unchanged if present. It is not an absence
  or failure of the target context. A sequence effect therefore produces
  one alternative containing this empty source structure.
- For a native structural source, an ordinary Action target builds a
  suspension. Traversal callbacks run only when forced, run again on
  replay, and never run for an empty source. Collection strictly receives
  the source including any already constructed action values, then forces
  those actions only when the resulting plan is forced. An owner-defined
  nominal source method controls its own callback construction timing.

```flux
choices(x: z): [z] := [x (+ x 10z)]
some : ?z := ?1 5z
none : ?z := ?0
present_choices := @>/ &choices some
empty_choice := @>/ &choices none
```

Here `present_choices` is `[?1 5 ?1 15]`; `empty_choice` is `[?0]`.

##### Shape-preserving dense traversal

Direct and first-class `@>/` and `@//` accept a dense source with a
concrete Optional, Result, Action, ActRes, or ActOpt effect. For a successful
outcome they rebuild a dense array of the new element type with exactly
the source shape. Callback order follows logical row-major coordinates,
not physical storage, so a transposed or strided view is visited in view
order. Rank zero has one cell; any zero extent means none. An empty
source calls no callback. Optional absence and typed failure preserve the
chosen effect's existing early-exit behavior. Ordinary Action still treats
a nested Result or Optional as data; only the explicit composed action
contexts apply their respective inner early-exit rule.

```flux
half(x: z): ?q := ?1 (/ x 2z)
view := |: [|[1z 2z] [3z 4z]]
halves := @>/ half view
collected := @// [|[?1 7z ?1 8z] [?1 9z ?1 10z]]

!^ =>
    ! print (#. (?! halves), ,. (?! halves), ,. (?! collected))
```

The output is `([2 2], [1/2 3/2 1 2], [7 8 9 10])`. An Action effect
builds a suspension; callbacks or collected actions run only when forced,
in row-major order, and replay on a second force. Dense traversal does not
supply an abstract structural witness, accept an abstract effect head,
or enumerate Cartesian choices. It remains subject to checked shape,
element, memory and work limits.

For sequence sources and sequence effects, collection and traversal
enumerate the Cartesian product in input order: earlier inputs vary
slowest. Zero inputs yield
one empty choice; any empty branch yields no choices. Traversal invokes
callbacks left to right and stops at the first empty branch, without
calling a later callback. Collection takes already evaluated sequences
and does not defer constructing their contents. The runtime checks
collection size, tracked memory and work budgets; those failures are
fatal. See [contextual choices](../examples/tacit/contextual-choices.flx)
for a runnable exact-arithmetic example.

See [optionals and results](#optionals-and-results) for lazy branch
selection, and [derived contextual operations](#derived-contextual-operations)
for single-layer joins and binary lifting. The operands of these
operations are strict, including callback construction. A callback that is
not selected is not invoked. An action containing a result still returns
the whole result unless the program explicitly chooses the combined
fallible-action operations above.

#### Constructor-polymorphic contextual operations

A complete function signature can qualify a unary constructor variable:
`functor ~m` admits map, `applicative ~m` adds injection and application,
and `monad ~m` adds bind and Kleisli composition. A Monad is also
Applicative and Functor; an Applicative is also Functor. Separately, a
Traversable is both Foldable and Functor, but need not be Applicative.

| Constructor | Functor | Applicative | Monad | Foldable | Traversable |
| --- | --- | --- | --- | --- | --- |
| Optional (`?a`) | Yes | Yes | Yes | Yes | Yes |
| Result (`a^e`, fixed `e`) | Yes | Yes | Yes | Yes | Yes |
| Sequence (`[a]`) | Yes | Yes | Yes | Yes | Yes |
| Action (`!a`) | Yes | Yes | Yes | No | No |
| `actres[e,a]` (fixed `e`) | Yes | Yes | Yes | No | No |
| `actopt[a]` | Yes | Yes | Yes | No | No |
| Admitted source nominal | With an explicit declaration | With an explicit declaration | With an explicit declaration | With an explicit declaration | With an explicit declaration |

Reusing one constructor variable never permits mixing contexts or changing
a fixed error type. An action of type `!(a^e)` or `!(?a)` supplies only
ordinary Action evidence until explicitly wrapped.

```flux
transform/2 : (~a -> ~b) -> ~m[~a] -> ~m[~b] | functor ~m => @:
inject/1 : ~a -> ~m[~a] | applicative ~m => @1
flatten/1 : ~m[~m[~a]] -> ~m[~a] | monad ~m => @>> .

chosen : ?z := inject 7z
double(x:z):z := * x 2z
both := transform &double [2z 3z]
```

The compiler checks these obligations at each instantiation. Built-in
calls use concrete operation identities; an abstract operation uses the
constructor evidence passed to its lexical function. Dispatch never inspects
a runtime value to choose an instance. For the effect of `@>/` and `@//`,
qualify an abstract constructor as `traversal ~m`. This implies Applicative
and Functor, but is not implied by either Applicative or Monad. The
six native contextual effects provide ordered kernels, which do not expand
to repeated strict `@::`. A source module may explicitly register a sealed
nominal adapter to one of the supported kernels. When updating source written for
the earlier built-in-only calculus, change an effect's `applicative`
qualifier to `traversal` if its body uses an ordered traversal or collection.
A nominal constructor does not acquire a contextual instance just by being
unary. Type-level lambdas are not available.

A complete canonical function signature may request inferred contextual
qualifications with `| _`. Only capabilities of the signature's own
quantified constructor heads are inferred; ordinary constraints remain
explicit. The checked module interface publishes the requirements, including
the distinct roles of the traversed structure and the ordered traversal
effect. On a kinded owner, a registered method can request the same
inference for its checked fixed-head requirements; the method still
needs a complete independently admitted signature.

```flux
>> walk
walk/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | _ => @>/

next(x: z): ?z := ?1 (+ x 1z)
walked : ?[z] := walk &next [4z 7z]
```

The exported type of `walk` includes `traversable ~t` for the source and
`traversal ~m` for the effect. At this call site the source is a sequence
and the effect is Optional.

#### Nominal contextual instance declarations

An owner-scoped declaration can collect the same registrations under
symbolic method roles. It uses the same lexical ownership, method
signature, contextual dependencies, and HIR admission checks as the
separate declarations:

```text
instance box ::
    @:  := map_box
    @1  := box_pure
    @:: := box_apply
    @>> := box_bind
```

The right-hand sides name local direct callables; inline method bodies
are not supported. `/:` and `@>/` register the independent Foldable and Traversable methods;
`@1` and `@::` must be supplied together. An attached payload slot
such as `instance reader[2] ::` fixes the other type parameters.
No algebraic property is inferred from registering a method.

A source module may explicitly register **one** map method for a generic
nominal type it declares, at module scope. Importing that type also makes its
instance available; even two aliases of the same module share the same
instance. The method itself need not be exported.

```flux
sample[~a] ::
    | sample_value ~a

functor sample ::
    map := &sample_map

sample_map(f: ~a -> ~b, x: sample[~a]): sample[~b] := ?= x =>
    sample_value v : sample_value (@ f v)

positive(x: z): b := > x 0z
mapped := @: &positive (sample_value 7z)
```

The referenced local direct callable must have arity two, complete
signature `(~a -> ~b) -> T[~a] -> T[~b]`, and separately quantified,
distinct payload variables. For a first-order owner this signature is
unqualified; kinded owners may require the fixed-head evidence described
below. A method may use other root callables (including
mutually recursive callable groups), constructors, and checked contextual
evidence. Before execution, admission checks the reachable closure of
such dependencies and rejects any read of an eager root value, even
under a nested closure or suspension. Abstract mapping dispatch accounts
for the registered methods its lexical constructor evidence can select.
The runtime installs the admitted callable closures without executing
their bodies before the lexical order of value initializers. The same
method backs direct map, `&@:` and
generic `functor ~m` instantiation; no runtime search or no-instance fallback
is performed. A user method is checked for types and admission, not as an
algebraic law or optimisation proof.

A nominal type with a Functor declaration may also provide a local
Applicative. The complete declaration contains exactly `pure` and
`apply`. The callable signatures are `~a -> T[~a]` and
`T[~a -> ~b] -> T[~a] -> T[~b]`, respectively. Arguments and result
must use the same nominal constructor, and the two variables in
`apply` must be distinct and unconstrained. The method provides `@1`
or `@::` in concrete, first-class, and constructor-polymorphic code.
As for the native unit, `@1` requires an expected output constructor.

```flux
box[~a] ::
    | boxed ~a

functor box ::
    map := &map_box

applicative box ::
    pure := &box_pure
    apply := &box_apply

map_box(f: ~a -> ~b, b: box[~a]): box[~b] := ?= b =>
    boxed x : boxed (@ f x)

box_pure(x: ~a): box[~a] := boxed x

box_apply(f: box[~a -> ~b], b: box[~a]): box[~b] := ?= f =>
    boxed g : ?= b =>
        boxed x : boxed (@ g x)

inc(x: z): z := + x 1z
unit : box[z] := @1 2z
mapped := @:: (boxed &inc) unit
```

A nominal Applicative can also declare a Monad. Its one method is the
local direct callable `bind`, with explicit unqualified signature
`(~a -> T[~b]) -> T[~a] -> T[~b]`, for distinct quantified variables.
The same witness backs direct `@>>`, its first-class reference, and
`monad ~m`. Kleisli composition `@>.` uses this checked bind.

```flux
box[~a] ::
    | boxed ~a

functor box ::
    map := &map_box
applicative box ::
    pure := &box_pure
    apply := &box_apply
monad box ::
    bind := &box_bind

map_box(f: ~a -> ~b, b: box[~a]): box[~b] := ?= b =>
    boxed x : boxed (@ f x)
box_pure(x: ~a): box[~a] := boxed x
box_apply(f: box[~a -> ~b], b: box[~a]): box[~b] := ?= f =>
    boxed g : ?= b =>
        boxed x : boxed (@ g x)
box_bind(f: ~a -> box[~b], b: box[~a]): box[~b] := ?= b =>
    boxed x : @ f x

step(x: z): box[z] := @1 (+ x 1z)
do_twice : z -> box[z] := @>. &step &step
value := @ do_twice 4z
```

Nominal Applicative and Monad alone do not provide the ordered
traversal-effect capability.

For a multi-parameter owner use a one-based payload position. Every other
parameter must be independently quantified and remain unchanged in every
occurrence of the context. A declaration may not specialize or equate fixed
arguments or use a payload variable as a fixed argument. A unary owner
defaults to position one. The position cannot change at uses or through
module aliases. Applicative and Monad declarations inherit their owner's
Functor position; an explicit position on either must agree. Each method's
signature preserves its fixed arguments through the contextual inputs,
callback results, and result context. An independently quantified unary
constructor parameter declared with `~m/1` may be fixed in a nominal
contextual or structural registration, but cannot be the payload.
Declare conditional contextual requirements on the method's own complete
local callable signature, for example `functor ~m`, `applicative ~m`,
`monad ~m`, or `foldable ~m`. With `| _`, infer the fixed-head
requirements and retain them in the checked method signature. The
existing per-capability or owner-scoped registration names that callable.
A method may require a capability stronger than the role it supplies. For example,
a Map implemented using the fixed constructor’s bind and pure can require
`monad ~m`.
A requirement on the source owner must name a fixed unary constructor
variable, not the changing payload, a concrete type, or an unrelated
variable. A Traversable source method still uses a distinct quantified
head for its ordered `traversal` effect.

```flux
shell[~m/1, ~a] ::
    contents : ~m[~a]

shell_map(f: ~a -> ~b, x: shell[~m, ~a]): shell[~m, ~b] | _ := shell =>
    contents := @: f (.contents x)

instance shell[2] ::
    @: := shell_map

sample : shell[?_, z] := shell =>
    contents := ?1 4z

inc(x: z): z := + x 1z
updated := @: inc sample
```

A concrete direct operation or first-class reference requires the
evidence requested by its selected method. For example, `@1` does not
gain the requirements of `@::` merely
because both are methods of Applicative. In contrast, instantiating an
abstract Applicative qualification requires the full Applicative and its
Functor prerequisite; instantiating an abstract Monad qualification also
requires bind. Each required head must supply the relevant evidence.
This decision is made by checked constructor identity; there is no
runtime search, overlapping instance selection, or implicit forcing.
Constructor heads may be quantified and fixed in a declaration, but
arbitrary type-level functions and constructor lambdas are not allowed.

An Applicative or Monad on a nominal type still does not imply ordered
traversal-effect evidence. A Traversable source and an admissible
`traversal` effect remain independent.

```flux
tagged[~key, ~value] ::
    | tagged_value ~key ~value

functor tagged[2] ::
    map := &tagged_map

tagged_map(f: ~a -> ~b, x: tagged[~key, ~a]): tagged[~key, ~b] := ?= x =>
    tagged_value key v : tagged_value key (@ f v)
```

#### Constructor-polymorphic folds and traversal

The source structure can also be abstract: `foldable ~t` supplies a
finite ordered structure for `/:`; `traversable ~t` supplies traversal
and implies both foldability and mapping. These witnesses are distinct
from the effect's `traversal ~m` evidence. Neither a monad qualification
nor an arbitrary unary constructor implies that it can be traversed.
Optional, Result with a fixed error type, and Sequence supply structural
witnesses; none of the action contexts does. The source's fixed error type
need not match the effect's error type. If both roles use the same
constructor variable, retain both independent qualifications.

```flux
walk/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | traversable ~t, traversal ~m := &@>/
fold/3 : (~b -> ~a -> ~b) -> ~b -> ~t[~a] -> ~b | foldable ~t := &/:
options(x:z):[z] := [x (+ x 1z)]
from_optional : [?z] := walk &options (?1 4z)
total := fold &+ 0z [1z 2z 3z]
```

These functions use the same ordered kernels after their lexical source and
effect evidence has been resolved. Invalid evidence is rejected before
execution; the runtime never falls back to evaluating an unavailable
callback based on the value's representation.

#### Nominal ordered traversal effects

An owning source module can explicitly admit an independently checked
Applicative as a traversal effect when its unary nominal record has exactly
one field named `value` of type `?~a` or `!~a`. Declare one indented
`value` entry under `traversal OWNER ::`; it identifies the carrier, not
a callable or a user-supplied scheduler. This declaration supplies the
effect role, not the source's `traversable` role.

```flux
ordered[~a] ::
    value : ?~a

wrap(value: ?~a): ordered[~a] := ordered =>
    value := value

map(f: ~a -> ~b, x: ordered[~a]): ordered[~b] := wrap (@: f (.value x))
pure(x: ~a): ordered[~a] := wrap (@1 x)
apply(f: ordered[~a -> ~b], x: ordered[~a]): ordered[~b] :=
    wrap (@:: (.value f) (.value x))

instance ordered ::
    @: := map
    @1 := pure
    @:: := apply

traversal ordered ::
    value

visit(x: z): ordered[z] := wrap (? (= x 9z) ?0 (?1 (// 8z x)))

!^ =>
    ! print (.value (@>/ visit [4z 2z]))
    ! print (.value (@>/ visit [9z 0z]))
```

This prints `?1 [2 4]` and `?0`. The second traversal never reaches the
division by zero: the first visit returns absence. The analogous Action
carrier uses `!~a` for both the field and the parameter to `wrap`; the
three methods above then operate on Action. An Action-carrying
`visit` would construct a suspension, and `! (.value pending)` would
force the suspension from a completed traversal plan `pending`.

The owner identity and carrier are checked
before execution; importing the owner through aliases does not create extra
instances. A different record shape, an arbitrary effect policy, or a bare
Applicative does not admit the adapter. Signatures and carrier identity
are checked; algebraic laws of user-defined methods are not proved.

In the native kernel, an Optional carrier visits callbacks in order and
stops at the first absence without calling later callbacks. With an Action
carrier the native kernel constructs a suspension; it neither calls the
callbacks nor forces their actions until the caller explicitly executes the
underlying `value`. An owner-defined nominal source method may construct a
callback's action eagerly; the checked signature does not prove deferral or
any algebraic law. Such a method can delegate to the native kernel when it
needs the native timing and early-exit rules.

For collection, already constructed input contexts evaluate in normal
strict operand order. The result is wrapped again as the same nominal
owner. Native cancellation, fatal diagnostics, work budgets, and typed
failure policies are unchanged.

#### Nominal structural instances

The declaring module may register a root fold with
`foldable T ::` and one indented `fold := &fold_T` method. The method
must be independently quantified at
`(~b -> ~a -> ~b) -> ~b -> T[~a] -> ~b`, with no payload qualifiers.
This supplies `/:` for the nominal constructor, including first-class
references and instantiation of `foldable ~t`. A standalone Foldable
for a multi-parameter type uses the same explicit payload-slot notation
as Functor, for example `foldable T[2] ::`. If the type also supplies
Functor, both declarations share its designated slot. Fold and
traversal preserve every other type argument.

A type with Functor and Foldable may register one
`traversable T ::` declaration containing `traverse := &traverse_T`.
Its local callable must have
`(~a -> ~m[~b]) -> T[~a] -> ~m[T[~b]] | traversal ~m`.
The payloads and the effect head are independently quantified. This
supplies the source role of `@>/` and, using a typed identity callback,
`@//`; the effect role still requires a separately checked ordered
traversal effect. In particular, declaring a nominal Applicative neither
grants nor substitutes for the effect capability.

The compiler checks signatures and lexical dependencies, not whether the
user method is lawful. A source method authors its own callback order and
construction timing. Calls do not implicitly force actions. A method that
must defer callback construction or propagate early termination should
delegate to the ordered traversal kernel of a built-in source.

The [tree module](../examples/modules/traversal/demo.flx) registers ordered
map, fold and traversal over a finite binary sum. Its method accepts any supported
`traversal ~m`: it collects leaves left to right with a bounded work
stack, uses the checked sequence traversal for the effect, and maps a
pure decoder over each successful result to restore the original tree
shape. It stops invoking the callback when the selected effect stops:
a Result failure, Optional absence, empty sequence choice, or fatal error.
The generic Action case calls no user callback until explicitly forced;
a Result returned by an ordinary action remains data.
Collecting the finite leaves is still strict, and normal structure,
depth, memory and work limits apply.

For each of these bind contexts the laws, using function-first bind, are:

```text
bind(f, pure(x)) = f(x)
bind(pure, m) = m
bind(g, bind(f, m)) = bind(x -> bind(g, f(x)), m)
map(f, m) = bind(x -> pure(f(x)), m)
```

These equations compare ordinary outcomes, including typed failures,
when both finite computations complete without fatal diagnostics or
resource exhaustion. For actions compare forcing the two
suspensions from equivalent initial host state, including the effects
in order, rather than comparing the suspension values. The equations
do not promise identical construction timing, resource accounting, or
fatal-diagnostic timing, and do not license changing the order in which
strict arguments are evaluated. In particular `act.pure (F X)` evaluates
`F X` immediately; use an action block to defer it.

### Text, regular expressions and dates

`str.upper`, `str.lower`, `str.trim` take and return `s`, using Unicode
rather than locale rules. `str.split DELIMITER TEXT : [s]` keeps empty fields, including
endpoint empties for an empty delimiter; `str.join DELIMITER PARTS : s`
inserts delimiters only between parts.

`str.graphemes TEXT : [s]` splits into Unicode 17 extended grapheme clusters
in input order, preserving the source bytes of each cluster.
`str.grapheme_count TEXT : n` counts those clusters without building a sequence.
Empty text yields `[]` or `0n`, respectively. The core string operations
`#`, `[:`, `:]`, `sect` and `rev` still use Unicode scalars, not clusters.

`str.nfc TEXT`, `str.nfd TEXT`, `str.nfkc TEXT` and `str.nfkd TEXT`
all return `s` using Unicode 17 normalization. NFC and NFD preserve canonical
equivalence; NFKC and NFKD also apply compatibility mappings.
The composed forms are NFC and NFKC. Normalization is explicit: input
literals, ordinary equality and the grapheme operations never normalize.

These utilities check the 8 MiB input ceiling and meter UTF-8 processing;
normalization also checks an 8 MiB output ceiling and admits scratch space
for combining runs, while grapheme splitting checks the collection limit
and tracks its result storage. Limit errors are fatal runtime diagnostics.

`rx.find PATTERN TEXT : (?s)^rxerr` returns the first leftmost whole
match or absence. Invalid or over-complex patterns give `badpattern s`
carrying the pattern. Unicode regexes exclude backreferences and
lookaround. Reference limits: 64 KiB pattern, 8 MiB search string.

`dt.days DATE : z^dterr` and `dt.date DAYS : s^dterr` convert between
proleptic Gregorian `YYYY-MM-DD` (0001–9999) and days since 1970-01-01.
Invalid values give `baddate s`. There are no time zones or clock times.

### Typed JSON

Pure `json.encode VALUE : s^jsonerr` and `json.decode TEXT : a^jsonerr`
use checked types. Decoding needs a concrete target: `n`, `z`, `q`, `d`,
`b`, `s`, `c`, unit, optionals, sequences, tuples and closed structural
or nominal records, not `r` or a dynamic JSON value. For generic records,
nested applications and regular recursive schemas are supported; recursive
schema expansion that changes the arguments without descending into an
existing type argument is not admitted for decoding. Null means unit
or absence according to type; `?()` and nested optionals are rejected
where they would conflate values. Encoding rejects present-null payloads.

Numerals are decoded without floating point, preserving wide integers
and decimal scale. Rational encoding requires a finite decimal
expansion. Object fields reconstruct in schema order; duplicate, missing
or unexpected keys are shape failures. Malformed text gives
`invalidjson s`. Invalid shapes, unsupported representations and codec
limits give `jsonshape s`; exhaustion of tracked runtime memory is fatal.
The codec caps input and output at 1 MiB, with bounds on nesting, nodes and
numeric expansion (1,000,000-digit decode budget). See the
[wide-integer, exact-decimal and duplicate-key example](../examples/library/json.flx).

## Tail execution

A saturated user call in a supported tail position uses the same checked
callable evidence without keeping an ordinary pending return frame. The
last expression of a block, a selected case or match arm, and the final
pipeline stage can be tail positions. Operand evaluation, result wrapping
and effects keep their ordinary order and boundaries. Tail transitions
still consume work; non-tail nesting and deeply recursive values are
bounded. See the [tail loop](../examples/tacit/tail-execution.flx) and
[runtime policy](implementation.md#runtime-policy).

## Native environment

Run `flux` or `flux repl` for the bundled interactive interpreter,
`flux --help` for options and `flux --version` for the language draft and
implementation version. The interpreter uses the same checked evaluator as
scripts and retains accepted declarations between submissions. Quote symbolic
names in the shell.

| CLI command | Purpose |
| --- | --- |
| `flux`, `flux repl` | Open the interactive interpreter; `repl` takes no file or script arguments |
| `flux FILE [-- ARGS...]`, `flux run-hir FILE [-- ARGS...]` | Run a checked script; the latter explicitly requires checked HIR |
| `flux check FILE`, `flux hir FILE`, `flux interface FILE` | Check, inspect HIR or list exports without running the script |
| `flux fmt FILE`, `flux fmt --check FILE` | Print formatted source or check it without rewriting files |
| `flux migrate --from VERSION --to current [--graph] FILE` | Print checked converted source or a graph of changed candidates; see the [migration guide](migration.md) |
| `flux migrate --to VERSION FILE` | Run an [intermediate source-only conversion](migration.md#intermediate-conversion-targets) for recovery |
| `flux doc [NAME]` | List native operations or explain a namespace or operation, e.g. `flux doc lin` or `flux doc '@:'` |
| `flux plan FILE` | Inspect candidate numerical plans without executing |
| `flux phases FILE`, `flux profile FILE [-- ARGS...]` | [Time or profile an execution](implementation.md#script-resource-profiling) |

| REPL commands | Purpose |
| --- | --- |
| `:help [NAME]`, `:doc NAME`, `:sig NAME` | Discover commands, native operations and checked declarations |
| `:type EXPR`, `:schema EXPR` | Inspect a static type or table schema |
| `:scope`, `:modules` | Inspect admitted bindings and imports |
| `:load PATH`, `:reset`, `:quit` | Admit declarations, reset the environment, or leave |
| `:view EXPR`, `:time EXPR` | Evaluate once for bounded display or timing |
| `:history`, `:replay N` | List accepted expressions or explicitly run one again |
| `:set`, `:set KEY VALUE` | Inspect or change presentation settings |

The discovery and static inspection commands never run initializers,
callbacks or suspended actions. A failed declaration or load leaves
the accepted environment intact. Quote a path for `:load` if needed.
Replay can repeat effects; resetting the environment cannot undo them.
Bare `:q` quits; `:q 5` is a Flux conversion. A terminal session begins
with the language and implementation versions and a short help hint.
Terminal editing and navigation use in-memory history; Tab completes native
names, admitted bindings and commands, or inserts indentation at the start
of a line. Enter continues incomplete input with indentation. Finish an
indented REPL submission with a blank line; Ctrl-C cancels pending input and
Ctrl-D leaves the interpreter.

The terminal editor highlights Flux literals, comments, symbolic operators,
native names, scalar types and REPL commands as input is edited, including
incomplete input. Highlighting uses canonical Flux lexical forms and does
not change parsing or evaluation. Set the `NO_COLOR` environment variable
(even to an empty value), or use `TERM=dumb`, to disable syntax colours.
Piped input and redirected output use a plain reader with no startup banner,
interactive prompts or syntax colours. To run a script named `repl`, give an
explicit path such as `flux ./repl`.

For example, enter these commands at the REPL:

```text
:doc lin.solve
:type / 17 6
:set ascii on
:view form [2n 2n] [1z 2z 3z 4z]
:time +/ [1z 2z 3z]
```

Structured display keeps exact values exact and shows logical array order
and table schemas. Limits include 20 table rows, 12 columns, 32 sequence
items, 100 dense cells, 32 characters per cell, nesting depth 8 and
64 KiB of output. `:set rows`, `:set cols`, `:set ascii` and
`:set display` control presentation. `:set precision` changes only
approximate display (1–17 significant digits or `auto`); it never rounds
a stored value. Display modes are `auto`, `plain` and `structured`.
Explicit `:view` always uses a bounded preview; plain previews use ASCII.
Implicit piped output keeps the existing plain transcript in auto mode.
Truncation is marked, and control characters are escaped in previews.

Source documentation uses consecutive standalone `---` comments
immediately before a declaration. Lookup follows checked names, including
exported members under import aliases. The compiler does not execute
comment examples while showing help. Triple-hyphen lines inside block
comments are ordinary comment content and do not supply documentation.

## Proposed and unimplemented

Static shape-indexed types, a package registry and native compilation
are unavailable. Checked deferred [queries](#deferred-queries-and-table-analytics)
and [IPC batch folding](#arrow-ipc-and-parquet) do not supply general
external streaming or out-of-core queries.
