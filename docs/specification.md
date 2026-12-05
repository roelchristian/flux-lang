# Flux language reference

**Draft 0.89 Economia II**

This reference defines Flux syntax, types, and library behavior. Each `flux` code
block is a complete source file. [Runnable examples](../examples/README.md) ·
[Implementation guide](implementation.md) · [Changelog](../CHANGELOG.md)

[Syntax](#source-grammar-and-layout) · [Functions](#tacit-function-algebra) ·
[Types](#types-and-inference) · [Arrays](#dense-arrays-and-indexed-sequences) ·
[Library](#standard-library-and-host) · [CLI and REPL](#native-environment)

## Source, grammar and layout

Flux source is UTF-8. Identifiers match `[a-z][a-z0-9_]*`, with `_` reserved as a
wildcard. Names such as `csv.read` and selectors such as `.reading` and `.1` have
distinct tokens. The lexer takes the longest applicable token: `-2z` is a literal
and `- 2z 1z` is a call. Booleans are `0b` and `1b`.

Syntax uses ASCII outside literals and comments. Double quotes delimit strings and
single quotes delimit one Unicode scalar. Flux preserves literal Unicode
scalars without normalization. Escapes include `\n`, `\t`, and `\u{HEX}`; unescaped controls are
forbidden. Source rejects literal bidirectional controls, including in comments. Use
a Unicode escape in an escaped literal to express one intentionally.

`--` starts a line comment, and standalone `---` marks [source
documentation](#native-environment). `{-` and `-}` delimit nestable block comments.
Inside a block comment, only the nested opening and closing markers have
special meaning. A line comment ends at the line break. An unclosed block
comment is diagnosed at its opener. Comments separate tokens. Comment-only
lines start no layout item, and a block comment contributes no indentation
or line breaks. Code after its closer resumes the opener's logical line.
Comment markers in literals are text. Interpolation fields follow ordinary
expression rules.

### Raw and multiline strings

For a raw string, put matching runs of hashes outside the quotes, as in `#"text"#`.
Backslashes are literal. Choose a different fence length if the body contains the
closing fence. Single-line raw strings stay on one line. Use `# "hello"` to take the
cardinality of an ordinary string.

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

Start a multiline string with three quotes followed immediately by a line break. The
closer must be the first non-space text on its line. Strip its margin of ASCII
spaces from each content line, except empty lines. Underindented content is an
error. Tabs beyond the margin and relative indentation are preserved. The opening
and closing line breaks are excluded. Other LF, CRLF, or CR bytes are preserved.
Ordinary strings process escapes. Hash-fenced strings retain them literally. Layout
ignores the contents, and module paths still use ordinary single-line strings.

To convert pre-Textus cardinality, separate the operator from the string.
[Migration](migration.md#intermediate-conversion-targets)

### Checked interpolation

Write `$"text {EXPR}"` or attach `$` to a multiline opening delimiter. Each field is
one pure expression in the enclosing scope. Fields evaluate once, left to right, and
implicitly render only checked scalars. Use `{{` and `}}` for literal braces. Fields
follow normal expression grammar, including comments, while the surrounding text
follows string rules. Separate a pipeline placeholder from a string with a space, as
in `$ "..."`.

```flux
name := "Flux"
version := 45n
!^ =>
    ! print $"{name} version {version}"
```

### Formatting functions

Attach `&` to a quoted template to make a pure curried function. Each anonymous hole
`{}` adds a parameter in text order. Annotate it as `{:s}` or `{:z}`, for example,
or supply a concrete scalar type from context.

Indexed holes such as `{2:s}` or `{2}` select an argument. Use every index from 1
through the highest, and keep repeated annotations consistent. Repeated holes reuse
the evaluated argument. A template uses anonymous or indexed holes, requires at
least one, and takes at most 64 arguments. Double braces to write them literally.

```flux
greet := &"Hello, {:s}!"
!^ =>
    ! print @ greet "Ada"
    ! print @@ &"{2:s}, {1:s}" ("Ada", "Lovelace")
```

Holes accept a fixed width and precision, as in `{:s:<12}`, `{2:r:^12.3}`, or
`{:>8}` with inferred type. Width is a minimum of 0–4096 Unicode scalars. Space
padding aligns left (`<`), right (`>`, the default), or center (`^`, with extra
space on the right). Precision is 0–1024. For `s`, keep that many Unicode scalars.
For `r`, round to that many fractional digits, ties to even. Only those types accept
precision. Write `.N` for precision alone and use ASCII digits. To format an
interpolation field, call a formatting function within the field.

### Canonical declaration forms

Tacit and named declarations both declare direct callables. Their arity comes from
the declaration and lexical evidence.

| Form | Contract |
| --- | --- |
| `x := EXPR` | Bind an immutable value. A function value is invoked with `@` or `@@`, not direct prefix application to the binding. |
| `(x, y) := EXPR`, `.{x, field := y} := EXPR` | Evaluate one RHS and bind the named fields immutably. The pattern must match every value of the checked type. |
| `f => BODY`, `f/N => BODY` | Declare a direct callable. An explicit N fixes the input count; otherwise lexical evidence determines it (unary by default). |
| `f(x, y) := EXPR` | Declare a direct callable. The parameter list determines its arity. |
| `t :: SCHEMA` | Declare a nominal record or sum type, optionally with type parameters. |
| `f/N := EXPR` | Declare a direct callable backed by any expression whose checked type supports N curried applications. |

This grammar uses quoted source tokens, brackets for an optional part, and braces
for repetition. [Layout](#restricted-offside-syntax) · [Type annotations and
qualifiers](#types-and-inference)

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

A file contains imports, exports, declarations, and optionally a final anonymous
action. Libraries omit the entry, and `main` is an ordinary name. Types and values
use separate namespaces. Annotate either all named parameters or none. Parameters
can share a type, as in `add(x, y: z): z`. A result annotation requires typed
parameters, and qualifiers require a complete signature. Write `f/N` with adjacent
tokens and an unsuffixed arity from 1–64. Callable exports record arity separately
from type.

Use four spaces per level, vertical operands for long expressions, and aligned
guards and fields. The idempotent formatter preserves tokens, parentheses, literals,
and comment wording. [CLI formatting](#native-environment)

### Irrefutable bindings

Use a tuple or record pattern to bind several immutable values. Patterns can nest.
`_` discards a slot, a bare record field binds its name, and `field := PATTERN`
renames or decomposes it.

```flux
(.{account, amount := due}, (_, paid)) :=
    (.{account := "Ada", amount := 10z}, (99z, 8z))
variance := - due paid
```

The right-hand side evaluates once. Tuple patterns require exactly the checked
arity. Record patterns require the listed fields. Bindings must cover every value of
the checked type, so constructor tests, literal tests, and sequence-length patterns
are excluded. Reject duplicate fields, duplicate names, and patterns that bind
nothing. Root bindings are values and need separately typed exports when a module
signature is required. Block bindings enter scope after their right-hand side.

A dense-vector declaration pattern consumes one element per slot, in order, when
shape checking proves the exact rank-one extent:

```flux
[|b_norm c_norm d_norm] := / [|6q 8q 10q] 2q
```

Each slot has the array's element type, and wildcards count toward the required
extent. Shape refinements and shape-preserving operations can prove the extent.
Dense-vector patterns belong only in declaration heads and require an array of the
matching rank and width.

Named sequence, table, dictionary, stream, and contextual generators allow
irrefutable patterns before `:`, as in `[+ x y ; (x, y): [(1z, 2z) (3z, 4z)]]`.
Bindings enter scope for later qualifiers and the projection. The callback checks
and binds each reached item. Dense axes take a single name.

### Ordo canonical syntax

Separate computational items with newlines and compact data fields with commas. Use
`|` before array dimensions, as in `array[z | 2 4]` or rank-zero `array[z |]`.
Semicolons separate [comprehension stages](#sequence-comprehensions) and are literal
text inside comments and literals.

Computational scopes are indented. Braces delimit data and types. The CLI,
formatter, REPL, and Rust APIs use canonical syntax for both root files and imports.
[Canonical builtin spellings](#canonical-spelling-and-compatibility) ·
[Migration](migration.md)

### Restricted offside syntax

A line-ending `=>` opens an indented block. The first significant line sets the
margin. Aligned lines start items, deeper lines continue expressions or open bodies,
and a dedent ends the block. Indent with spaces. Ignore blank lines and comments
when finding items, and treat delimiters and arrows inside literals as text.
Explicit delimiters shield their contents from the surrounding margin. Write
`= >` to keep the comparison tokens separate.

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

An indented `:=` body can contain local declarations and a final value. Deeper
prefix operands can continue an expression, but dedenting before all operands is an
error. Indent fields or variants after `::` to omit type braces. Group arrow-bodied
match and recovery subjects before the arms. An arrow body inside a tuple, sequence,
or table can set its own margin, and its sibling elements cannot complete its calls.

```flux
sq/1 : z -> z => * . .

total := | =>
    .. 1z 5z
    @: &sq $
    +/ $

!^ =>
    ! print total
```

This prints `55`. [Fallible action tails](#combined-fallible-actions)

### Concordia source migration

For older builtin names, use the [canonical spelling
table](#canonical-spelling-and-compatibility) and [intermediate
converters](migration.md#intermediate-conversion-targets).

### Ordo source migration

For older braces and statement separators, see [reviewing a
migration](migration.md#review-a-migration).

### Brevitas forms at a glance

These compact forms use bindings of the checked types described in the linked rules.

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

[Pipeline](../examples/basics/pipeline.flx) · [Axis
reduction](../examples/mathematics/axis-reduction.flx) · [Composed
actions](../examples/io/composed-actions.flx)

### Brevitas spelling changes

Quoted source paths and parenthesized export lists remain valid. Review token
boundaries when [migrating older source](migration.md).

An attached path `.outer.inner root` means `.inner (.outer root)`. To retain the
older prefix order, write `.outer .inner root`. Separate independent tokens, as in
`+/ [1z 2z]` for a sequence sum and `+/[1] A` for an axis sum.

In a registered callback position, a bare callable head is reified. Group a computed
callback as `@: (make 1z) xs`. Inside the group, a lone `.` marks a tacit section.
Write `@: (make &.) xs` to pass the identity function value to an ordinary call. In
a pipeline, `?: (.keep $) $` uses a computed mask, and `?: .keep $` uses a row
callback.

## Expressions and evaluation

Calls are strictly prefix. Parentheses group an expression; `()` is unit,
`(a, b)` a tuple of at least two elements, and `[a b]` an ordered sequence
without commas. `:=` binds immutably. Operands evaluate left to right,
including strict Boolean `&&` and `||`. Control forms are exceptions:

- `? CONDITION YES NO` evaluates only the selected branch.
- `? =>` introduces ordered guard lines of the form `CONDITION : VALUE`.
  Only the selected value is evaluated. A final `_ : DEFAULT` is required.
- `?? FALLBACK OPTIONAL` evaluates OPTIONAL first and FALLBACK only on absence.

A pure block returns its final value. A `| =>` pipeline evaluates its source once
and runs one or more stages. In each stage, `$` denotes the preceding value. The
pipeline returns its last stage. [Pipelines](../examples/basics/pipeline.flx)

Use `|> =>` for unary tacit stages. Write a source expression first in a value
pipeline. In a unary tacit body, the pipeline starts from the function's input.

```flux
sum_large_squares => |> =>
    @: (* . .)
    ?: (> . 100z)
    +/

total := |> =>
    .. 1z 100z
    sum_large_squares
```

Each tacit stage takes the whole preceding value once. Construct it after the
previous stage completes, evaluating its captures before calling it. Use local
bindings when expanding a pipeline whose capture order matters. Tacit stages take
their input through tacit notation and keep contextual values intact. The
implementation allows up to 24 stages after the source, within the expression depth
limit.

`|>> =>` connects stages with checked `@>>`. The source and stage results share a
context, including the error type for Result. Optional absence and typed failure
skip the continuation. An Action pipeline is constructed here and runs on explicit
force.

For compact pipelines, attach parentheses to the opener and separate source and
stages with semicolons, omitting a trailing separator. The same source and scope
rules apply to `|(...)`, `|>(...)`, and `|>>(...)`. A plain `|(...)` needs a
top-level semicolon to distinguish it from absolute value.

```flux
total := |>(.. 1z 100z; sum_large_squares)
sum_large_squares => |>(@: (* . .); ?: (> . 100z); +/)
next(x: z): ?z := ?1 (+ x 1z)
next_twice => |>>(next; next)
multiple := |(3z; + $ 1z; * $ 2z)
```

Nested delimiters keep their own separators. When a sequence starts with a `|(...)`
expression, put a space after `[` to avoid the dense-array opener.

Declare `%%` as a prefix callable with explicit adjacent arity. Export it with `>>
%%`, qualify it as `alias.%%`, and reify it with `&%%` or `&alias.%%`. Attached
derivatives follow the fixed-arity rules.

```flux
%%/2 : z -> z -> z => +
sum := &%%
value := %% 4z 3z
```

Exactly two attached percent signs spell `%%`. Separate two ordinary percent
operators as `% %`.

## Tacit function algebra

Declare a directly callable function without naming its inputs:

```flux
sq => * . .
cube => * . sq
fourth => sq sq
affine => + (* _ _) _
difference => -
```

`name => BODY` takes its arity from lexical evidence: the highest positional index,
the number of holes, a complete bare callable's arity, or a modifier's fixed
invocation arity. Bare `.` requires one input. Without evidence, arity defaults to
one. Resolve bare aliases before parsing operands. An alias cycle needs one explicit
arity, and inconsistent evidence is a syntax error.

`name/N => BODY` fixes the direct operand count and tacit input count. Use it to
ignore inputs (`first/2 => $1`, `constant/3 => 42z`) or return a residual function
(`difference/1 => -`). Older unary declarations may need an explicit `/1` during
migration. [Arity conversion](migration.md#intermediate-conversion-targets)

Write the body inline or indented. In expression position, a line-ending `Name =>`
constructs a nominal record if Name resolves to its constructor. Direct operands
evaluate once in order before body construction. Captures wait for a saturated call.
[Direct calls](../examples/tacit/callable.flx) · [Imported
callable](../examples/modules/callables/demo.flx)

### Inputs, constants and captures

In a unary tacit body, `.` is its input. Outside it, `.` and `&.` are first-class
identity. Selectors such as `.field` and `.1` have distinct tokens. Use adjacent
unsuffixed indices in `$1` through `$N`. Bare `$` belongs to explicit pipelines.
Each `_` consumes a distinct input in written order, so `* _ _` multiplies two
inputs and `* . .` squares one. Use indices to repeat or reorder inputs. Within one
scope, holes and explicit inputs are mutually exclusive.

Grouping and indentation preserve the input scope. Nested anonymous functions and
callback slots start their own. Ordinary captures supply no input evidence. Each
tuple counts as one argument.

Numerical, string, character, Boolean, and unit literals form constant branches with
their usual types. Write `@= EXPR` to capture a pure ordinary expression or lexical
value. Captures lack access to positional inputs, evaluate once at construction in
source order, and run even if invocation skips their branch. A captured action stays
suspended. Expansive captures prevent generalization.

### Branches and application

A known-arity head combines branches directly. In operand position, a bare callable
or function value is a complete branch and receives the enclosing inputs in order.
For example, `+ sq sq` adds two squares, `+ (sq sq) .` adds the input to its fourth
power, and `+ sq sq .` has an excess operand. A bare head with no written operands
is itself a branch, as in `difference => -`.

Group nested applications with parentheses or a child indentation margin. For
explicit branch lists, use `@, =>` or `@. =>`.

```flux
<< "math"

sq : q -> q => * . .
norm : q -> q -> r =>
    math.sqrt
        +
            sq $1
            sq $2
```

Declarations, imports, builtins, constructors, and selectors supply lexical head
arities. Use a general fork for a combiner without known syntactic arity:

```text
@ =>
    COMBINER
    BRANCH
    ...
```

The first operand is the combiner function. Evaluate the following 1–64 branches
once, left to right, then apply the combiner to their results. A nonnullary
constructor can serve as a branch or combiner. Effect execution requires an action
scope.

### Composition and products

| Form | When invoked |
| --- | --- |
| `@. F G` | Apply F to the result of G on the inputs. |
| `@. =>` | Stack 2–64 functions on separate lines; invoke the lowest first. |
| `@, F G` | Apply F and G to the same inputs, left to right, and return a pair. |
| `@, =>` | Stack 2–64 branches; return their results as a tuple in source order. |
| `@& F G` | Apply the unary functions to the respective fields of one pair input. |
| `@* F G H` | Evaluate G and H once on the inputs, then combine their results with F. |
| `@* F . H` | Combine the original input with the result of H. This replaces the retired `@? F H` hook. |

Evaluate captures in source order. For example, `.x (.1 .endpoints)` gets the first
endpoint's x coordinate. [Projection](../examples/tacit/projection.flx) ·
[Branches](../examples/tacit/forks.flx) · [General
forks](../examples/tacit/generalised-forks.flx)

### Applicatio: application modes and attachments

An attached unsuffixed count fixes arity at parsing time. Type checking selects the
domain.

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

Forms with an additional callback slot take up to 63 data operands. Direct counted
application takes up to 64. A permutation uses each index once. Construct callable
operands in source order. Invoke chains from the right and tuple products or fork
branches from the left. Contextual composition preserves suspension.

Check aligned sequence lengths and dense broadcast compatibility before calling any
element callback. Dense Cartesian maps advance the rightmost array fastest. Views
are traversed in logical order. A rank-zero qualifier supplies boxed rank-zero
cells. Use named operations for computed configurations.

`F@:` derives aligned mapping from F's known arity. `F@>` and `F@>/` derive unary
bind and traversal. `F@[r …]` attaches cell ranks, with the first rank touching the
opener as in `F@[1 0 2]`. It can rank-lift a registered intrinsic reducer, as in
`+/@[1] matrix`. `F@` keeps unary map and N-ary applicative semantics. Use
registered derivatives as listed.

Use the versioned converter to preserve older computed callee grouping and capture
timing. [0.87 migration](migration.md#convert-to-the-current-draft)

### Explicit optional projection paths

`.customer?.address?.city ROOT` crosses only the Optional boundaries marked with
attached `?.`. Evaluate ROOT once. An absent marked field skips the rest and yields
absence. All marked boundaries share one Optional result. An unmarked Optional
endpoint remains a nested payload. Use the path as a unary callable, a registered
callback, or an explicit reference. For a selector followed by a question-mark
condition, write `.field ? …`.

### Executing and propagating a typed result

In a fallible action scope, `!^ ACTION` abbreviates `^? (! ACTION)`. Force once,
return the successful payload, or propagate recoverable failure to the current
boundary. Fatal diagnostics still stop execution. `!^ =>` opens the scope.

### Ordinary callback positions and counted application

A registered callback slot reifies a resolved callable or projection, as in `@: sq
xs`, `@/ + xs`, and `>: .date rows`. A shadowing value remains a value. Outside
registered slots, write `&` for an ordinary callable reference.

Parenthesized sections use their own tacit inputs, as in `@: (* _ 2z) xs` or `?: (>
. 100z) xs`. Parentheses without tacit inputs can instead group a computed function,
as in `@: (builder 3z) xs`. Use `&.` there for the ordinary identity value.

A named source callable can register a unary callback operand explicitly
using an attached `/1` on the parameter and a function-type annotation:

```flux
apply_one(f/1: z -> z, x: z): z := @ f x
inc : z -> z => + . 1z
demo := apply_one inc 3z
via_tacit => apply_one (* _ 2z) .
```

The `/1` parameter marker allows reification and unary sections at the call site. In
the body, `f` remains a function value. The role follows exported arity through
imports and aliases and appears in `flux interface`. Only named declarations support
these unary slots. Unmarked parameters take ordinary prefix operands, even when
function-typed. Write every source operand explicitly.

`@@N F X1 … XN` supplies 2–64 arguments to a function value. Attach the unsuffixed
count. Like `@@ F (X, Y)`, `@@2 F X Y` evaluates the callee and operands left to
right before invocation. The callee slots of `@`, `@@`, and `@@N` accept a bare
callable of positive arity, a selector, or an explicit function value. Group a
computed callee as `@ (builder 3z) x`. [Older ungrouped
callees](migration.md#review-a-migration)

### Contextual operators

In a tacit body, a contextual callback slot denotes the function itself.

| Body | Operation |
| --- | --- |
| `@: sq` | Map `sq` over the unary input. |
| `@: sq $2` | Map `sq` over the selected input. |
| `?: (> . 0z)` | Filter the unary input with a positive element predicate. |
| `@/ *` | Reduce the unary input without a seed; the result is optional. |
| `/: + 0z`, `\: + 0z` | Fold or scan the unary input using a seed. |
| `@[] 3n +/` | Apply the sum callback to each full width-three window of the unary sequence input. |
| `? (> . 0z) . -:` | Evaluate the condition, then only the chosen branch. |

Imports preserve native callback slots and arity, and source imports preserve
authored unary callback roles. A qualified fold takes its one-based axis explicitly:

```flux
<< "arr"
axis_total : array[z] -> array[z] => arr.fold 1n + 0z
```

Write the source branch in a multi-input body. The operation keeps its ordinary
type, order, and failure rules.

### Anonymous tacit arity

`&(BODY)` infers the arity of a first-class tacit function. `&N:(BODY)` fixes it at
1–64, with adjacent punctuation. For example, `&(- $2 $1)` subtracts the first
argument from the second. The layout forms `& =>` and `&N: =>` use the same input,
capture, and generalization rules.

Omit the unary source for reusable transforms such as `&(@: sq)`, `&(@[] 3n +/)`, or
`&(/: + 0z)`. A bound function in a registered slot is the callback. An inferred
unary function reads a local callback when invoked, so an empty input need not read
an uninitialized local. Use `@=` to capture a computed configuration or callback.

```flux
width := 3n
rolling := &(@[] (@= width) +/)
```

Use a nested explicit-arity function for a combiner with independent inputs.
[Multiple inputs](../examples/tacit/nary.flx) · [Partial
application](../examples/tacit/partial.flx)

### Combinators outside tacit blocks

`@. G H`, `@, F G`, and `@& F G` construct unary functions from two function values,
evaluated once from left to right. Reference them with `&@.`, `&@,`, and `&@&`. Use
`@ (.field ROW) X` to call a selected function or `@ .field ROW` to invoke the
selector. [Invocation order](#composition-and-products) ·
[Combinators](../examples/tacit/combinators.flx)

### Operatoria: function modifiers

A modifier evaluates its operands once, left to right, then returns a curried
function. References such as `&@~` allow partial application.

| Construction | Invocation |
| --- | --- |
| `@~ F` | Swap two curried arguments: supplying X then Y calls F on Y then X. |
| `@** N F` | Apply F successively N times to one input. F preserves the input type; N is a natural. Zero steps return the original input. Iterations and callback work are metered. |
| `@# K F` | Apply F to rank-K cells of an array, as in `arr.rank K F ARRAY`. |
| `@*: F` | Apply the binary F to the Cartesian pairs of two dense arrays, as in `arr.outer F A B`. |
| `@>[] W F` | Construct a unary sequence function; on input XS, apply `@[] W F XS`. |

A modifier branch receives the enclosing inputs, as in `back/2 => @~ -` or `offset/1
=> @** 3n inc`. Tacit counts, ranks, and widths are literals or `@=` captures.
Ordinary constructors accept computed operands. Iteration stops on a fatal
diagnostic and leaves any returned action suspended.

Checked input, callback, and result types select a contextual operation or qualified
constructor evidence before execution. A unary body can omit the source, as in
`collect/1 : [z] -> ?[z] => @>/ next`. [Contextual calculus](#contextual-calculus) ·
[Modifier examples](../examples/tacit/modifiers.flx)

### Compositio

`@>. G F` evaluates G then F once and constructs a function that computes `@>> G (@
F X)` on X. In a tacit body, F receives the original inputs and G is a unary
continuation. Infer the context for `&@>.` from the expected type or its operands.
[Bind contract](#contextual-calculus)

`@// SOURCE` and `&@//` collect a checked context from an evaluated source. The item
type, result type, or signature's applicative evidence selects the context. An
unconstrained empty sequence is ambiguous. Collection preserves structure. With
sequences of choices it returns Cartesian combinations.
[Traversal](#ordered-structural-traversal)

## Named and first-class functions

`add(x, y: z): z := + x y` declares a callable with two direct operands. Write
lambdas as `\x -> EXPR` or `\(x: z, y: z) -> EXPR`. Callable headers are visible
throughout their scope. A callable resolves values visible at its declaration.
Values become visible after their declarations and initialize in order. A forward
call that reads a pending value fails checking when the read is evident, or fails at
runtime when opaque. Locals and parameters can shadow callables.

Use `&add` for a curried function value. Builtins and selectors that support
references include `&+` and `&.reading`. `@ F X` passes one argument, even if X is a
tuple. `@@ F ARGS` evaluates F and an argument tuple of at least two fields, then
passes the fields in order. Undersaturation returns a residual function without
running the body.

A saturated direct call with scalar parameters and result lifts over one layer of
sequences or dense arrays. Primitive types and variables qualified by `num` or
`exact` count as scalar. For example, `inc(x: z): z := + x 1` accepts `inc 2` and
`inc [2 3]`. Collection, unconstrained, action, and residual-function types use
ordinary application. Use `@:` or `@:N` to map a function value explicitly.

A lifted call evaluates operands once in written order. At least one is a sequence
or dense array. Check equal sequence lengths or dense broadcast shapes before
invoking the body. Sequences and dense arrays cannot mix or nest in lifted operands.
Scalars are reused across the result. A valid empty result skips the body. A
rank-zero array has one cell. Bodies run in index order, row-major for arrays, with
no implicit force. [Broadcasting](#elementwise-operations-and-broadcasting)

### Declared arity without named parameters

`name/M := EXPR` declares a direct callable whose checked right-hand side supports M
curried applications. For example, `after/1 := @. &sq &inc` builds the composition
when called, and `add/1 : q -> q -> q := &+` returns a residual `q -> q`.

Evaluate direct operands once, left to right, then build and apply the function. A
partial reference delays the right-hand side until saturation. To build the function
at binding time, write `name := EXPR` and call it with `@`. Omit `/M` in references
and tacit operands. [Functions and inference](../examples/basics/functions.flx)

## Types and inference

Annotate with `:` and convert with an explicit conversion operation. Omitted types
are inferred where context suffices.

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

Write `~name` for a type variable. Repeated names in a signature share one variable
and one kind. `~m[a]` marks constructor kind and requires a complete argument type.
A row tail marks row kind. Use `_` to infer an ordinary type where allowed.
Apostrophe variables require migration.

Rank-one instantiation freshens quantified variables and constraints. Variables free
in the environment, including captures, stay shared. Named functions generalize
after their dependency group. Value bindings generalize literals, unit, names,
references, lambdas, and tuples, sequences, records, or tacit blocks with
nonexpansive constituents or captures. `@.`, `@,`, and `@&` are nonexpansive when
both operands are. Other applications, applied constructors, pipelines, actions, and
fallible blocks retain shared monotypes and reject universal annotations.

Named signature variables are rigid. They cannot specialize, unify with other rigid
variables, or escape into enclosing monotypes. Lambda parameter variables are local
inference variables and can generalize at an eligible binding. [Inference and
function values](../examples/basics/functions.flx)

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

Check local callables and values in dependency groups, including references inside
closures and suspended actions. Acyclic helpers can generalize for callers
regardless of written order. Here `both` uses a forward callable at two types:

```flux
demo(u: ()): (z, s) :=
    both(x: z): (z, s) := (id x, id "flux")
    id(x) := x
    both 1z
```

Check recursive groups monomorphically, then generalize eligible bindings under the
value restriction. Callable and value declarations can share a group. A dependency
reached only on call or force may be lazy, while eager value cycles and inferred
polymorphic recursion are errors. Distinct rigid variables stay distinct. Shared
unresolved overloads may require annotations, including across closures.
Initialization and effects keep their order.

### Unary constructor polymorphism

Quantify over an outer constructor with `~m[a]`. Checking fixes the kind and
constructor while retaining the payload type.

```flux
keep(x: ~m[~a]): ~m[~a] := x
nested(x: ~m[~m[~a]]): ~m[~m[~a]] := x
maybe : ?z := keep (?1 7z)
items : [z] := keep [2z 5z]
```

Each instantiation chooses the same head for every occurrence of a constructor
variable. Eligible heads include Optional, Sequence, Action, Result, `actres[e,a]`,
`actopt[a]`, and nominal types with one ordinary parameter or an explicitly
designated payload slot. Result and `actres` keep the error type fixed and vary the
success type. [Nominal payload slots](#nominal-contextual-instance-declarations)

A nominal head is identified by its lexical declaration, payload slot, and fixed
arguments. Tuples, bare constructor values, and arbitrary partial or type-level
applications are excluded. Using an operation on an abstract head requires the
appropriate checked evidence. An abstract head passed to another generic callable
must come from a quantified lexical signature. [Constructor polymorphism
example](../examples/tacit/genus.flx)

### Unary constructor parameters on nominal types

In a nominal header, `~m/1` declares a unary constructor parameter and `~a` declares
an ordinary parameter. A field can use `~m[?~a]`. Constructor slots take a bare
constructor variable or a native head: `!_`, `?_`, or `[_]` for Action, Optional, or
Sequence. In ordinary annotations those spellings still request an inferred payload.
Value slots require complete types.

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

A field can nest constructor parameters, as in `~f[~g[~a]]`. A variable keeps the
same head at every occurrence. The checker substitutes first-order heads. Declare
contextual capabilities separately for the resulting type.

### Checking and elaboration

Checking resolves lexical identities, structural requirements, numeric domains, and
lifts before execution. This includes indirect and tacit calls. Runtime checks cover
dynamic shapes, bounds, and domain errors. User-defined interfaces use explicit
evidence. [Typed HIR](implementation.md)

A result type can constrain an overloaded call and its callback. A dense result can
require a dense input. A sequence result alone can come from a sequence or table
input. Direct map defaults to sequences when context permits, and array dimensions
remain dynamic.

A later use can settle a supported overloaded primitive's monomorphic partial
application. All uses must agree. Apply defaults where available and annotate
remaining overloads. Expansive bindings stay monomorphic and a consumer uses the
declared type of a module export. [Calculated types](../examples/tacit/calculus.flx)

### Explicit interfaces and exact relations

Use a generic nominal record with callable fields as an interface. An optional
`method/N : TYPE` annotation checks that the complete curried type accepts at least
N arguments. The field is still named `method`.

```flux
mapping[~a, ~b, ~input, ~output] ::
    run/2 : (~a -> ~b) -> ~input -> ~output
transform(w: mapping[~a, ~b, ~input, ~output], f: ~a -> ~b, x: ~input): ~output :=
    @@ (.run w) (f, x)

seqmap: mapping[z, z, [z], [z]] := mapping { run := &@: }
optmap: mapping[z, z, ?z, ?z] := mapping { run := &@: }
```

Supply the witness explicitly. A witness can contain checked functions from a
constrained generic constructor. The witness and call can infer input and output
container types independently. Nominal identity matters even when method signatures
match. Supply associated types as ordinary type parameters.

For exact division, independently quantified inputs with `exact` constraints can
share a rational result. This also works with sequence and dense lifting when the
outer types are known.

```flux
ratio/2 : ~a -> ~b -> q | exact ~a, exact ~b => / $1 $2
```

`ratio 1n 4d` yields `1/4` and `ratio 1r 4d` fails checking. Unannotated overloads
keep their usual defaults. [Explicit witnesses](../examples/tacit/universalia.flx)

## Symbolic families and migration

Flux uses a fixed operator vocabulary. The lexer and parser determine token
boundaries and operand counts before type checking. Use `flux doc NAME` for an
operator's arity and supported contexts.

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

Registered suffixes group related operations by convention.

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

`@**` derives repeated composition from power. `@*:` uses Cartesian pairs, while
`@*` combines explicitly written branches.
[Modifiers](#operatoria-function-modifiers) · [Contextual
operations](#contextual-calculus) · [Windows](#window-application) ·
[Streams](#lazy-sequences-and-bounded-batches-fluxus)

### Canonical spelling and compatibility

Keep compound tokens attached and separate independent tokens. Write `* .`, `* *`,
`@ &f X`, `@ .field`, `@ .1`, `@ #`, `@ ~`, and `@* *` when the symbols are
separate. Keep meaningful attachments such as `$1`, `.field`, `~a`, `:q`, `&f`,
`f/2`, `-2z`, and tacit capture `@=`.

Keep `@[]`, `@>[]`, and `@][` contiguous. Use `@ [ … ]` for application to a
sequence, `@] [` before a separate bracket, and `@[ &+/ XS` for a prefix window.
`@[:` still lexes as `@` then `[:`. Use `[&@[ ]` for a sequence containing a
prefix-window reference, or `[&@[]]` for a full-window reference. [Older application
syntax](migration.md#intermediate-conversion-targets)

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

`sect` keeps its arity, and `rev`, `form`, and `dim` remain available. The listed
legacy modifier spellings and `@?` require conversion. Tacit `@*`
and `@.` remain valid. Preserve lexical shadowing, capture timing, and evaluation
order when rewriting them. Use `@ =>` for computed combiners.
[Migration](migration.md)

### Constantia source migration

The 0.45 converter reads 0.41 source. Separate selectors from independent operators
in `# .field X` and `*/ .field X`. The table type `#.{ field : z }` and named array
operations remain valid. [Intermediate
converters](migration.md#intermediate-conversion-targets)

Help includes operations, function constructors, and grammar forms, such as `flux
doc '$'`. Bare `@>` is retired. `~=` is recognized but unimplemented. Use `rev` for
reversal.

## Exact and approximate numerics

Unsuffixed integers use the expected numeric type or default to `z`. Unsuffixed
fractions default to exact `q`. Suffixes fix the domain, and scientific notation
uses `r`. Naturals are nonnegative. Integers and rationals can exceed machine width,
and rationals reduce to positive denominators. Decimals retain written scale, so
`1.20d` has coefficient 120 and scale 2, with no distinct negative zero. Reals are
finite IEEE 754 binary64 values.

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

Numeric equality and hashing ignore decimal scale and the sign of real zero.
Pointwise sequence operations take equal lengths or broadcast a scalar. `==`
compares compatible whole values. Exceeding the exact-bit or scale limit is a
diagnostic. [Wide arithmetic](../examples/mathematics/exact.flx) ·
[Rationals](../examples/mathematics/rational.flx) ·
[Rounding](../examples/mathematics/rounding.flx) ·
[Approximation](../examples/mathematics/approximation.flx)

## Algebraic types and matching

Declare a nominal sum with indented alternatives after `::`. Constructors take one
operand per payload type. Nullary constructors are values. Export the sum name to
expose its constructors. Type parameters and applications use adjacent brackets.

```flux
tree[~a] ::
    | leaf ~a
    | node tree[~a] tree[~a]
```

Separate multiple type arguments with commas. Infer arguments from payloads and
context, annotating phantom parameters where needed. `tree[z]` and `tree[s]` are
distinct types. Nominal records use the same parameters.

```flux
box[~a] ::
    item : ~a
wrap(x:~a):box[~a] := box { item := x }
rows:#box[z] := #[]
```

Each record construction infers fresh type arguments from its fields and expected
type. A projection substitutes the actual arguments, so `.item` on `box[z]` yields
`z`. The declaration fixes nominal identity and field order across imports and empty
tables. Parameters range over complete types, with ordinary nominal constructors.

Use `::=` at module root to abbreviate a type in annotations. An alias expands to
the existing type and supplies no constructor or contextual registration.

```flux
reconerr ::
    | rejected s
money ::= d
matrix[~a] ::= [|~a]
outcome[~a] ::= !<~a^reconerr>
```

Supply all alias arguments in adjacent brackets. Aliases can refer forward. Reject
cycles and oversized expansions even in unused aliases. Each parameter is an
ordinary type variable used in the body. An alias can abbreviate a fixed dense
shape. Aliases are private to their defining module. Exported signatures expose
their expanded types.

`?= VALUE =>` evaluates VALUE once, then runs the first matching indented `PATTERN :
BODY` arm with fresh immutable bindings. Arms must match the subject type, share an
output type, cover every case, and be reachable, including for nested alternatives.

Patterns include `_`, unqualified binders, fixed-arity constructors, tuples, record
fields, `?0` and `?1 P`, Booleans, unit, and sequences. A record can omit fields.
Constructor names take priority over binders. Repeated fields or binders in one arm
are errors.

Use the same patterns as layout clauses on a callable:

A callable can use the same patterns directly as layout clauses:

```flux
measure : ?z -> z =>
    ?0 : 0z
    (?1 item) : item
```

A clausal declaration defaults to unary. `name/N` takes N separate patterns per
clause. A tuple pattern takes one argument. Each clause uses `:` followed by an
expression or indented block, and all clauses share one recursive name. Evaluate
operands once and choose the first matching clause, with the same coverage,
reachability, and duplicate-binder checks as `?=`. Parenthesize an initial
conversion-name body where it could be mistaken for a clause.

`[]` matches an empty sequence and `[P Q]` matches exactly two items. `[P Q | tail]`
also binds the remaining sequence, possibly empty. Use a name or `_` for the rest
and write at least one prefix pattern. The limit is 64 prefix patterns, with
separate nested coverage bounds. These patterns accept sequences. The scalar cases
are the literal forms listed above. [Recursive trees](../examples/basics/trees.flx)

## Collections, records and tables

Sequences are ordered and can contain duplicates. Tuples can mix types. A structural
record infers its fields, while a nominal record uses its declared schema. Use `.
=>` for a structural body and `row =>` for a resolved nominal constructor.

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

Align fields at the body margin. Deeper expressions supply field values, and a
dedent closes the record. Field declarations are values with no local bindings.
Constructors resolve in the usual lexical scope, including nested and qualified
names. Record bodies can occur inside tuples, sequences, and tables. Group identity
as `(.)` before a separate block opener.

Use commas and an optional final comma in compact declarations, types, and patterns:
`.{ a := 1z, b := 2z }`, `row { name := "a", count := 3z }`, and `row :: { name:s,
count:z }`. Project with `.field` or a one-based tuple position such as `.1`. Table
fields project to column sequences. Projection can infer an open row requirement.

An attached path is one unary selector. Evaluate segments left to right, so
`.latest.value x` means `.value (.latest x)`. Reify the path with `&.latest.value`.
Each segment uses ordinary projection and preserves Optional and Result boundaries.
Separate independent selectors with whitespace, as in `.value .latest x`. [Older
selector order](#brevitas-spelling-changes)

A projection bundle evaluates its root once, then selects fields in source order.
`.[.a .nested.b] root` returns a tuple, with two or more paths separated by spaces
or commas. `.[first := .a, second := .nested.b] root` returns a structural record
with comma-separated unique labels. Both take up to 24 paths and use ordinary
projection rules. Reify with `&.[.a .b]`, or omit `&` in a registered callback
position. A bare bundle is a unary tacit branch. Use a space between `.` and `[`
when they are separate tokens.

Use `.= PATH VALUE ROOT` to replace a field and `.@ PATH F ROOT` to transform it.
Both take a named, total field path and keep the root's type, field order, and other
fields. F receives the old field once and returns the same field type. Updates are
immutable and do not force actions or enter contexts. Omit ROOT in a unary tacit
body. Use a first-class lens for a dynamically chosen path.

Bundle one to twelve edits with `.={status := "closed", customer.active := 0b} row`
or `.@{customer.name := normalize, amount := (* . 2z)} row`. In `.={…}`, `:=`
replaces and `=>` transforms. In `.@{…}`, `:=` transforms. Use bare attached paths.
Sibling paths are allowed, and duplicate or overlapping paths fail checking.
Evaluate edit operands once in source order, evaluate the root once, then perform
edits in source order.

In an ordinary structural record, `.{ .. prefix, total := 3z, .. suffix }` evaluates
each spread once and inserts its fields in written order. Spreads use the disjoint
merge rule of `rec.merge`, including the open left-row restriction. Duplicate labels
are errors. Up to twelve spreads are allowed in ordinary structural records only.

`.{site, slot}` takes lexical values in written order. In a tacit product, `.{.site,
.slot, millimetres := .level}` takes each pun's label from its last named segment.
Labels must be unique after expansion. Members of a tacit tuple or record share the
input: `describe => (#, +/)` returns its count and sum. An initial `&` supplies a
function value, as in `operation := &+/`. Ordinary overload rules still apply.

`select => .{customer.{id, name}, amount, date}` selects bare field names from its
unary input and rebuilds a structural record in written order. Nested groups keep
their field label and require ordinary field access through every segment.

A table is an ordered sequence of same-type record or tuple rows with a schema.
`#[...]` builds a table. `#:` takes a row sequence or nonempty record of
equal-length columns, and `:#` extracts rows. Give ambiguous empty values a type.
Empty results retain schemas and field order, and zero-field tables retain their row
count.

`?:` filters sequences or tables in order by predicate or equal-length Boolean mask.
`+:` concatenates compatible collections and keeps duplicates. `*.` zips
equal-length sequences, and `*:` forms their Cartesian product. `.:` returns an
optional item at a one-based sequence or table index, or an optional value at a
dictionary key.

Write dictionary literals as `#{ key : value, key : value }`, with an optional final
comma. Grouping (`=:`) also builds dictionaries. Keys share one `hash` type and
values share one type. An empty literal needs context, as in `empty:{s:z} := #{}`.
In insertion order, evaluate each key once and check for duplicates by Flux key
equivalence before evaluating its value. A duplicate is fatal. Rendering and mapping
preserve insertion order.

Sequence and table sorts, including executed query sorts, and sequence grading
evaluate one key per item in source order. Ascending and descending sorts are
stable. A failed comparison is fatal. The runtime charges comparison work before
sorting, tracks permutation storage, and polls for cancellation during native
ordering.

### Attached relational keys

Attach a nonempty list of selectors to sort (`>:[.date]` ascending or `<:[.date]`
descending), group (`=:[.id]`), or keep the first row per key (`=.[.id]`). Keyed
distinct keeps source order and sequence or table layout. Separate selectors with
spaces or commas. Grouping, distinct, and joins use tuple keys in written order with
Flux hash equality. Sorting uses stable passes from last selector to first, giving
lexicographic order without tuple `ord`. A proven columnar shortcut may use one
stable permutation with the same work charge.

`*=[.id] LEFT RIGHT` and `*?[.id] LEFT RIGHT` are attached inner and left equijoins.
A path can select a key, and each schema checks it independently. An arbitrary
computed key takes an expanded callback form. [Join ordering and missing
rows](#relational-operations)

Omit the source of keyed sort, group, and distinct in a unary tacit body. A join
with one written table takes that table on the right. Use `=. [.id]` for whole-value
distinct over a singleton branch rather than keyed distinct, including when
converting 0.85–0.86 code. Use `df.distinctby KEY ROWS` for a computed distinct key.
[Migration](migration.md#review-a-migration)

### Shared-key joins and grouped summaries

`*=: KEY LEFT RIGHT` and `*?: KEY LEFT RIGHT` are shared-key inner and left
equijoins. Evaluate a computed key once, before evaluating the tables. A
capture-free selector or selector tuple can be checked independently against both
schemas when the key type agrees. Ordering, duplicates, equality, and unmatched rows
follow the two-key operation. With one table in a unary tacit body, the input is the
left table.

Attach a record projection immediately after the key brackets to build result rows:

```flux
ledger := #[.{id := 1z, due := 10z, paid := 7z}]
accounts := #[.{id := 1z, name := "example"}]
variances := *=[.id]{id := .1.id, name := .2.name, variance := - .1.due .1.paid} ledger accounts
```

A projected field is a unary tacit term over the joined pair. Use a space before a
first-field pun, as in `{ .2.name}`. The whole join completes before projection
construction. Project rows in join order and retain the checked schema on empty
results. A left join supplies an Optional right row. Map it explicitly, as in `name
:= @: .name .2`.

`*?+[.id]` and `*?0[.id]` keep left rows with and without matches, respectively.
They preserve left order and optional-key equality and emit each qualifying left row
once. For computed keys, use `df.semi` and `df.anti`.

`=:/ KEY SUMMARY TABLE` evaluates all keys, then calls the unary summary once per
group in first-occurrence order. Each group table retains the original schema and
row order. Output fields are `key` and `summary`, in that order. For example, `=:/
.city (+/ .amount) rows` returns one sum per city.

Write `=:/[.city]{total := +/ .amount, count := #} rows` for a flat result. Attach
the selector list and the summary fields. Each key field takes the last segment of
its path as its label. Keys come before summaries, each in written order. All labels
must be unique. The source may be implicit in a unary tacit body.

Flat aggregation keeps the original row and group order, evaluates keys before
summaries, and runs the summaries in field order with captures constructed once.
Both aggregate forms keep the checked schema for empty input and return a contextual
summary as an ordinary value.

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

Attach an unsuffixed width from 2–64. Evaluate sources once, left to right. Unequal
aligned lengths fail. An empty Cartesian source yields no tuples after all sources
evaluate. Check Cartesian cardinality against runtime limits before allocation.
These forms take strict sequences.

### Sequence comprehensions

Write `[PROJECTION ; SOURCE, PREFILTER ; POSTFILTER]` for an ordered sequence
comprehension. The semicolon at bracket depth distinguishes it from a literal. Any
prefilters trail the source, and postfilters follow the second semicolon. Separate
multiple filters with commas. Each returns `b`. Order and duplicates are preserved.

The ordinary source expression evaluates once in the enclosing scope. Projection and
filters are unary tacit bodies. Evaluate a whole stage before constructing the next
one, including its captures. An inner comprehension's source can use the outer
input, and its projection takes its own source items. Contexts remain intact and
actions remain suspended. Use an ordinary reduction on the result.

```flux
xs := [-5z 2z 4z 12z]
before := [* . . ; xs, > . 10z]
after := [* . . ; xs ; > . 10z]
nested := [[* . . ; .] ; [[2z 3z] [4z]]]
sum_large := +/ [* . . ; .. 1z 100z ; > . 100z]
```

`before` is `[144]`, `after` is `[25 16 144]`, and `nested` is `[[4 9] [16]]`.
[Runnable comprehensions](../examples/basics/comprehensions.flx)

Start a named comprehension's source stage with `name: SOURCE`. Subsequent
qualifiers can be generators, `name := EXPR` bindings, or Boolean guards. Each sees
earlier bindings and the enclosing scope. The projection sees them all. Traverse
left to right, with the last generator varying fastest. A false guard skips later
qualifiers and projection for that row. Each reaching row evaluates a local binding
once. Postfilters take projected values as their unary input, beyond the scope of
the generator bindings.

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

`pairs` is `[(2, 1, 3) (2, 2, 4) (3, 1, 4) (3, 2, 5) (3, 3, 6)]` and `filtered` is
`[(1, 2)]`. [Named comprehensions](../examples/basics/comprehensions-named.flx)

### Dense comprehensions

`[| PROJECTION ; ARRAY]` maps over a dense array in row-major order and keeps its
shape. To construct a rank-one array from a sequence, use a named generator.

```flux
grid := [|+ (* x 10z) y ; x: [1z 2z], y: [3z 4z 5z]]
twice := [|* . 2z ; grid]
```

Named dense generators use independent strict sequences, one per axis, up to the
rank limit. Evaluate sources once in written order outside the generator scope. The
projection sees all bindings and the last axis varies fastest. An empty source keeps
its zero extent and skips projection. Each projected value, including a collection,
is one cell. This form accepts only generators as qualifiers.

### Stream comprehensions

`stream[PROJECTION ; SOURCE]` constructs a replayable plan. Attach the name to the
bracket. A shadowing `stream` binding keeps its meaning. Use stream sources or
explicitly adapt a sequence with `stream.from`.

Evaluate the first source at construction. Downstream demand drives projections,
guards, and dependent generators. Named bindings, prefilters, and postfilters follow
the sequence syntax. Each traversal opens a fresh cursor and enumerates depth first,
with the rightmost generator varying fastest. An infinite inner stream can prevent
progress to later outer elements. A bounded consumer can stop early, and actions
remain suspended.

```flux
<< "stream"
pairs := stream[(x, y) ; x: stream.range 1n 3n, y: stream.range 1n x]
first := stream.collect (stream.take 3n pairs)
```

`first` is `[(1, 1) (2, 1) (2, 2)]`. [Lazy
traversal](#lazy-sequences-and-bounded-batches-fluxus)

### Ordered dictionary entry sources

In a named sequence, table, or dictionary comprehension, use `(KEY, VALUE):
DICTIONARY` to enumerate entries in insertion order. The checked generator receives
each pair like a sequence item. The complete source stage precedes the dependent
projection.

### Table and dictionary comprehensions

`#[ROW ; SOURCE, ... ; POSTPREDICATE]` follows sequence qualifier and postfilter
rules. Its source can be a sequence or table, including in named generators. Visit
table rows in stored order. Project a record or tuple, and retain its row schema
when empty.

`#{KEY : VALUE ; SOURCE, ...}` projects key and value as separate unary bodies, or
as ordinary expressions in a named generator's scope. Keys satisfy `hash`. Evaluate
and check each key for duplicates before evaluating its value. Preserve insertion
order. Use prefilters to select input before constructing the dictionary. A
postfilter is unavailable.

```flux
xs := [1z 2z 3z]
squares := #[(., * . .) ; xs, > . 1z ; < .2 10z]
selected := #[(.2, .1) ; squares, > .2 4z]
lookup := #{ x : y ; x: xs, y := * x x, > y 1z }
```

[Table and dictionary examples](../examples/basics/comprehensions-collections.flx)

### Open structural rows

`.{ value:q, | ~r }` requires a rational field and allows other fields. `#.{
value:q, | ~r }` is its table type. A repeated tail shares remaining fields.
Distinct tails are independent, and row variables have their own kind. Missing or
conflicting fields fail checking.

Returning the tail preserves extra columns. Adding a field requires proof that its
label is absent from the tail, even on empty tables. Use `df.structural T` to view
nominal fields structurally while keeping names, order, types, and values. Already
structural named-field tables return unchanged. `#:` on column records and
`df.extend` need a closed schema of sequences. Reconstruction from rows can preserve
an open tail. [Open rows](../examples/tables/open-rows.flx)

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

`rec.path` and `rec.drop` require authored named projections and cannot be reified.
Other operations accept first-class lenses and callbacks. Returned actions stay
suspended. Merge and drop require structural records. [Nested field
update](../examples/basics/record-paths.flx)

### Sequence operators and reductions

`# X` counts sequence items, string scalars, or table rows. `.. LOW HIGH` is an
inclusive ascending integral range and is empty for LOW > HIGH. `[: N X` takes a
prefix and `:] N X` drops it, up to the length. `sect START COUNT X` uses one-based
START and returns up to COUNT items. Zero is invalid, and a positive out-of-range
start gives empty. These operators and `rev X` preserve the collection kind. String
positions count Unicode scalars. `,. XSS` flattens one sequence level, and `|: XSS`
transposes equal-length rows. Both sort directions keep tie order.

Sequence reductions take sequences. Project table columns first and use the axis
forms for arrays. The empty identities for `+/`, `*/`, `&&/`, and `||/` are zero,
one, true, and false in the checked domain. `+ A B` also joins scalar strings, and
`+/ XS` joins strings in order with `""` for empty `[s]`. These string overloads
preserve scalars, require string types, and observe the 8 MiB text limit and runtime
budgets. [Dense reductions](#reduction-scan-and-contraction)

```flux
greeting := + "hello" " world"
letters := +/ ["a" "b" "c"]
nothing : s := +/ []
```
`>/ X` and `</ X` return optional extrema, absent on empty input. `/: F SEED XS`
folds from SEED, and `\: F SEED XS` scans including the seed. A seeded fold over
Optional or Result calls F once with SEED and a present or successful payload. It
returns SEED on absence or failure. All operands evaluate strictly even if F is
never called. The error payload is untouched.

`@/ F XS` evaluates F and XS once in order, then left-folds with `F:a -> a -> a`
from the first item. Its `?a` result is absent for empty input and present without
calls for a singleton. Contextual items pass through as values. `@/ &- [10 3 2]`
gives `?1 5`. [Sequence calculus](../examples/basics/sequence-calculus.flx)

`|: q` transposes q, while `|:q x` takes the absolute value of a conversion. Write
`@ /` when application and division are separate. Tuple separators can adjoin
selectors. [Canonical collection spellings](#canonical-spelling-and-compatibility)

[Current statistical operations](#statistics-probability-and-inference-statistica) ·
[Compatibility](#statistical-compatibility-operations) ·
[Percentiles](../examples/statistics/percentiles.flx) · [Descriptive
statistics](../examples/statistics/descriptive.flx)

## Dense arrays and indexed sequences

`array[a]` has one element type and a checked dynamic shape. Logical order is
row-major, with the last coordinate fastest. Nested sequences keep their own type
and layout. Rank-zero shape `[]` contains one cell. A zero extent gives an empty
array and keeps that axis.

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

Import `arr` for qualified operations such as `arr.reshape`, which takes a sequence.
An ambiguous `&#*` or `&form` needs a sequence or array input type. Separate
independent tokens as in `# .values R` and `# * A B`. `#.{ field:a }` is still a
table type. [Sequence counterparts](#sequence-operators-and-reductions)

`.:#[1 2] A` uses literal natural coordinates. `.: [1n 2n] A` is optional lookup and
`.:[1] INDICES A` is axis gather. Standalone `#[` opens a table.

`arr.get` accepts a known literal coordinate vector or a binding carrying that
vector. Dense construction, supported operations, and fixed-shape named parameters
can prove the bounds. Use `.:` or `arr.at` for dynamic coordinates or unknown
bounds. Reify a shaped wrapper to carry the proof through application or
composition:

```flux
<< arr
first(a: [|z | 2]): z := .:#[1] a
getter := &first
```

A saturated wrapper checks its input shape even if a caller erased that shape.
Access checks coordinates defensively and follows logical order through views.

`[|` starts a rectangular literal. Evaluate leaf cells in row-major order using the
rules of `#*`. Require equal row shapes and keep rows and cells at distinct depths.
Parenthesize a sequence-valued cell. Empty literals give a length-zero vector, and
nested empty rows retain their zero extent. Use `#*` for rank zero, computed shapes,
or dimensions unwritable as rows.

```flux
v : [|z | 3] := [|1z 2z 3z]
m : [|z | 2 3] := [|
    [1z 2z 3z]
    [4z 5z 6z]
]
scalar : [|z |] := #*[] [7z]
```

`[|a]` is `array[a]`. `[|a | DIMS]` and `array[a | DIMS]` use the same refinements,
with an empty shape section for rank zero. `[a]` denotes a sequence.

### Optional shape refinements

Use `array[a | DIMS]` to refine a named or tacit parameter, result, or immutable
value, including within Optional or either Result payload. `array[r | 3 4]` fixes
two dimensions and `array[r |]` fixes rank zero. Each dimension is an unsuffixed
natural, an independent wildcard `_`, or a signature-local variable such as `~m`.
Repeated dimension names require equal extents. Every result variable comes from an
input of the declaration. Dimension and type variables are independent. Admit at
most 16 axes and 64 dimension variables per callable. `array[a]` leaves shape
dynamic.

```flux
<< "arr"
matmul/2 : array[z | ~m ~k] -> array[z | ~k ~n] -> array[z | ~m ~n] =>
    arr.mul $1 $2
a := form [2 3] [1z 2z 3z 4z 5z 6z]
b := form [3 2] [7z 8z 9z 10z 11z 12z]
product : array[z | 2 2] := matmul a b
```

A known input mismatch fails at a direct call during checking. For a dynamic input,
check the contract at saturation after evaluating all operands and before running
the body, including for references, curried or tuple calls, and exports. A mismatch
is fatal. Charge work for annotated arguments, wrappers, and axes. Visit only actual
Optional and Result payloads, so inactive paths bind no slots. A shape path can
cross up to 16 wrappers.

A noncomputed result refinement needs a proof. Literal construction and reshape,
permutations, broadcasting, reductions, and contractions can supply one. A wildcard
still requires a proven rank. Known references and literal-axis operations can
propagate facts through composition and saturation. Computed configurations and
opaque calls can leave shapes dynamic. Bounds and runtime resource checks still
apply. A shaped Result contract covers its annotated branch. Concrete Optional or
Result traversal (`@>/` and `@//`) preserves the dense input shape in the present or
successful array. `lin.solve` likewise shapes a successful output from its
right-hand side while retaining its ordinary error payload.

```flux
<< "lin"
solve/2 : array[q | ~n ~n] -> array[q | ~n] -> array[q | ~n] ^ linerr =>
    lin.solve $1 $2
```

A callable's result dimensions can use prefix `(+ D1 D2)` and `(* D1 D2)`
expressions. Leaves are unsuffixed naturals or variables from direct shaped input
arrays. Each expression admits up to 16 levels and 127 nodes, including leaves.
Input shapes cannot use arithmetic, and inactive Optional or Result inputs cannot
supply variables for it.

Reject proved contradictions statically. On a successful saturated return, evaluate
the computed contract for each actual shaped branch, even if the checker already
knows that shape. Check left and right operands before their operator, with checked
native-index arithmetic and work per operator. Static simplification cannot suppress
overflow or change that order. Constant and variable-only result shapes still
require static proofs.

```flux
flat_matrix(x: array[z | ~m ~n]): array[z | (* ~m ~n)] :=
    form [# x] (,. x)
prefixes(x: array[z | ~n]): array[z | (+ ~n 1)] := \: &+ 0z x
twice(x: array[z | ~n]): array[z | (+ (+ ~n 1) 1)] := prefixes (prefixes x)
```

Write `array[a | ~frame... SUFFIX]` to bind all axes before a fixed suffix on a
direct input. The dots touch the name and the frame may be empty. A callable can
bind up to eight frame names. A repeated name requires the same rank and extents.
Distinct names are independent, and a name cannot denote both a frame and a scalar
axis. A result may carry a direct input frame under Optional or Result. The caller
checks dynamic inputs at saturation and dynamic returns at return. No variadic
relation is inferred.

```flux
carry(x: array[z | ~frame... ~n]): array[z | ~frame... ~n] := x
compatible(a: array[z | ~frame... 2], b: array[z | ~frame... 3]): array[z | ~frame... 2] := a
choose(a: array[z | ~x... 2], b: array[z | ~y... 3]): array[z | ~y... 3] := b
```

Use one `broadcast` qualifier to relate two distinct direct input frames to a fresh
result frame. The output counts against the frame limit and must appear in the
result. Apply ordinary trailing-axis compatibility to the frames, including empty
extents and rank zero. The qualifier checks shapes and leaves values and trailing
cells intact.

```flux
combine(a: [|z | ~left... 2], b: [|z | ~right... 2]): [|z | ~out... 2] | broadcast ~left ~right ~out := + a b
```

Known inputs can prove the derived frame or reveal a contradiction. Otherwise, at
saturation check all evaluated inputs, then derive the frame before invoking the
body. Validate the actual shaped result branch on return.

Named references, partial applications, literal tuple calls, and supported
compositions can carry proven shapes. A literal-rank modifier preserves a known
frame, and Optional or Result mapping can carry the callback's proof for the mapped
branch. These guarantees cover the supported call forms and direct wrapper paths.
Inspect the contracts with `flux interface` or `:sig`. [Shape
frames](../examples/mathematics/shape-frames.flx) · [Matrix
products](../examples/mathematics/matrix-products.flx)

### Cells, frames and windows

A rank-K cell consists of the last K axes. The leading axes form its frame. A
rank-zero cell is an array with shape `[]`.

| Operation | Contract |
| --- | --- |
| `arr.rank K F A` | Pass each trailing rank-K cell of A to F. K cannot exceed the rank of A. Collect results in the frame shape, without implicitly stacking array-valued results. `arr.rankmap` is the same operation. |
| `arr.rank2 [KA KB] F A B` | Pass trailing rank-KA and rank-KB cells to a checked binary function. Broadcast only the two frames, using the ordinary trailing-axis rule. The two cell shapes and element types need not match. Collect results in the broadcast frame shape. |
| `arr.stack S CELLS` | Append cell shape S to the frame shape of the dense array of dense cells. Every present cell must have exactly shape S. The explicit shape remains meaningful even for an empty frame. |
| `arr.window AXES WIDTHS A` | Take a shared-storage view of every full unit-stride window. AXES lists distinct one-based axes; WIDTHS supplies one positive natural width per axis. Shorten each selected axis to `max(length - width + 1, 0)`, then append the window widths in their supplied order. No axes returns a view of the original shape. |
| `arr.@[] AXES WIDTHS F A` | Apply a unary callback to each dense window cell. Use the same axes, widths, frame shape and cell order as windowing followed by rank mapping. The callback's result is one element of the frame, not an extra axis. |

Call the rank callback once per frame coordinate in row-major order. An empty frame
makes no calls. A zero-width cell at an existing coordinate is passed as an empty
array. Import `arr` for qualified windowing, or use unqualified `@[]` for sequences.
[Windowed sensor frames](../examples/mathematics/tensor.flx)

| Operation | Contract |
| --- | --- |
| `arr.gather AXIS INDICES A` | Replace the selected axis length with the number of indices and select slices in the listed order. Repeated indices repeat the slice. |
| `arr.scatter AXIS INDICES REPLACEMENTS A` | Return an array with A's shape and element type, replacing the selected slices immutably. REPLACEMENTS must have A's shape except that AXIS has length `# INDICES`; it does not broadcast. The last occurrence of an index wins. |

Both return `?array[a]` and use one-based axes and indices. Invalid axes and
replacement shape mismatches are diagnostics. A zero or out-of-range index gives
absence. Gather checks indices before admitting the output shape. Scatter checks the
replacement shape first. Empty indices give a zero-width gather or an unchanged
scatter.

### Elementwise operations and broadcasting

Lift numeric `+`, `-`, `*`, `/`, `//`, `%`, `**`, `-:`, absolute value, `math.sqrt`,
the ordinary comparisons, Boolean `~`, `&&`, `||`, and conversions `:n`, `:z`, `:d`,
`:q`, `:r`, `:cx`. Each cell uses ordinary scalar rules, with Boolean results for
comparisons. Unary operations preserve shape, and lifted multiplication is
elementwise.

A scalar broadcasts across the array. Two arrays align trailing axes and pad missing
axes with length one. Each pair must match or include one singleton, which expands
to the other length. Zero with one gives zero. Zero with a length greater than one
fails. The operation checks shapes before computing elements, including for function
values. Sequences broadcast separately from dense arrays.

`==` compares whole arrays with compatible equality-supporting elements. Shapes must
agree for equality, even when both arrays are empty. Hashing excludes arrays.

### Attached axis and rank qualifiers

Use `+/[1 3] A` to sum along distinct original axes. Start each lane at zero.
Traverse the selected axes in written order, last selected axis fastest, and keep
unselected axes in original order. `+/[*] A` selects all axes in original order and
returns a rank-zero array, including zero for empty input.

Attached brackets take literal naturals, apart from the all-axis sum wildcard. Axes
are one-based and cell ranks may be zero. Put a space before a separate sequence
operand. Use qualified `arr` functions for computed axes and ranks.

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

Rank qualifiers have 1–63 entries, fixing the number of array operands. `@:[0]`
passes boxed rank-zero arrays. Array-valued results stay boxed per frame coordinate.
Attached forms need no import.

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

`arr.red AXIS F A`, `arr.fold AXIS F SEED A`, and `arr.scana AXIS F SEED A` select
one existing axis. `arr.reds` and `arr.folds` take distinct one-based axes, keeping
unselected axes in original order and varying the last selected axis fastest. With
no selected axes, each element is a one-item cell. Unseeded reduction starts from
the first item and produces an Optional. Seeded fold uses SEED, which may have a
different type from the elements. An empty frame makes no calls. An empty cell gives
absence, the seed, or a scan containing only the seed. Contextual values stay
intact.

| Operation | Contract |
| --- | --- |
| `*/. A B` | Equivalent to `arr.dot`: multiply and sum equal-length rank-one arrays; return a scalar. |
| `*/: A B` | Equivalent to `arr.mul`: multiply rank-two arrays of shapes `[m k]` and `[k n]` to obtain `[m n]`. |
| `arr.diag A` | Return the main diagonal of a rank-two array as a rank-one array of length `min(m,n)`. |
| `arr.zip F A B` | Apply a checked binary function to broadcast pairs. |
| `arr.outer F A B` | Apply F to pairs in A-major then B order; concatenate the input shapes. |
| `*/# L R A B` | Equivalent to `arr.contract`: pair axes listed in L and R. The lists must have the same length; each paired dimension must agree. The output shape concatenates the unselected axes of A and B, each in original order. |
| `arr.conv AXES KERNEL A` | Valid convolution over distinct one-based axes. Match one positive kernel dimension to each axis; output shape is the window frame, without appended cell axes. Flip kernel weights on every selected axis; traverse each input window in row-major order over the supplied axes. |

`*/.`, `*/:`, and `*/#` need no import and can be reified or called tacitly. Their
arities are two, two, and four. Write `*/ .field R` for a reduction followed by a
separate selector.

Contraction and convolution use a common checked scalar domain and accumulate from
zero in the supplied axis order. An empty contraction cell gives zero, and
contracted axes must match exactly. Contracting all axes gives a rank-zero array,
while `*/.` returns a scalar. Two empty contraction axis lists give a tensor product
using only multiplication. With no convolution axes, supply a rank-zero kernel and
multiply each element by that weight. Multiply-accumulate steps consume work.

### Attached fold and scan derivatives

Attach `/` or `\` to a known binary callable, as in `minus/` or `math.hypot\`. Use
the unary derivative directly, tacitly, or with `&`. A value binding does not supply
direct arity. `name/N` still declares arity, and whitespace separates independent
tokens. Intrinsic `+\` and `*\` are inclusive scans.

Attach `/:` or `\:` for a seeded fold or scan, as in `combine/: seed xs`. A dense
fold accepts a literal axis list, as in `combine/:[1 3] seed a`. A dense scan
accepts one axis, as in `combine\:[2] seed a`, and includes the seed in each lane.

```flux
minus(a:z,b:z):z := - a b
difference := minus/ [10z 3z 2z]
running := minus\ [10z 3z 2z]
```

`difference` is `?1 5` and `running` is `[10 7 5]`. Reduce left to right from the
first item, and return absence when empty. Inclusive scan starts from the first item
and gives one result per input item. Empty and singleton sequences make no reducer
calls. Use the seeded form to include an initial seed.

`f/[AXES] A` reduces one or more axes with the order and Optional contract of
`@/[AXES]`. `f\[AXIS] A` scans one axis inclusively and preserves shape. Both
preserve authored callback order for nonassociative operations and keep returned
actions suspended.

### Attached map and contraction derivatives

`R/F` maps before reducing. F can be a known unary callable, projection path, or
unary section. A known binary mapper pairs items of two equal-length strict
sequences. Evaluate F once before the sources. Check lengths and admit the mapped
buffer before callbacks. Complete the map in order before reducing, without
constructing a separate sequence of tuples. Mapped elements retain contextual
values.

For paired dense axes, attach either one axis per operand or two equal-width
vectors, as in `+/*[[2 1] [3 1]] a b`. The paired-axis kernel follows the written
axis order.

```flux
xs := [1z 2z 3z]
ys := [4z 5z 6z]
squares := +/(* . .) xs
dot := +/* xs ys
```

`squares` is `14` and `dot` is `32`. Intrinsic reducers keep their identities. A
named reducer folds left from the first item and returns absence for an empty
sequence. Reify the derivative with `&`. A space in `+/ .field X` separates the sum
from a projection. Parenthesize a positional selector when using it as a mapper, so
a compact projection such as `*/.1` keeps its meaning.

With a binary mapper, pair contracted axes of equal length. The frame concatenates
the unselected axes of A and B in original order. The generic operation maps each
cell's pairs before left-folding and returns one Optional per cell, absent for empty
cells. Visit cells in frame order. Numeric `+/*[L R]` uses the typed zero and
ordered multiply-accumulate contraction.

### Indexed sequence operations and limits

| Operation | Contract |
| --- | --- |
| `arr.windows W XS` | Return full, overlapping windows of positive natural width W in input order. A wide window yields no rows. |
| `@[] W F XS` | Apply a unary callback of type `[~a] -> ~b` to each full window in sequence XS. Return the ordinary sequence of results `[~b]`. |
| `arr.select IS XS` | Gather by one-based natural indices, allowing duplicates and reordering. Return absence if any index is invalid. |
| `arr.grade KEY XS` | Return a stable ascending permutation of one-based indices. Evaluate KEY once per item; keys must satisfy `ord`. |
| `arr.permute IS XS` | Reorder by a complete permutation. Reject missing, repeated or invalid positions. |

Check shape, counts, and permutations before allocating output or running callbacks.
All modes preserve logical view order and scalar rounding. Reductions and
contractions use ordinary ordered arithmetic without fused multiply-add. Host quota
exhaustion is fatal. [Runtime limits](implementation.md#runtime-policy) · [Dense
views](../examples/mathematics/dense-views.flx) ·
[Contractions](../examples/mathematics/matrix-contraction.flx) · [Axis
reductions](../examples/mathematics/axis-reduction.flx)

### Window application

`@[] W F XS` maps over full overlapping windows of width W and stride one. Evaluate
operands once, left to right, then check positive width and admit the windows. A
width greater than the input length yields no windows. Run F once per admitted
window in source order.

Window and neighborhood callbacks return ordinary values, including intact contexts.
A fatal error stops traversal. Use `&(@[] 3n +/)` for a reusable function, with `@=`
for computed captures. `@>[] W F` evaluates W then F at construction and defers
calls until invocation. Omit the source in a unary body, or write it as in `roll/2
=> @[] 3n +/ $2`. [Moving summaries](../examples/tacit/windows.flx) · [Execution
shortcuts](implementation.md#numerical-execution-plans)

### Sequence neighborhoods (Vicinitas)

These operators apply a unary callback `[~a] -> ~b` to ordinary sequence
slices and collect the resulting values in an ordinary `[~b]`.

| Operation | Callback order and slices |
| --- | --- |
| `@[ F XS` | Nonempty prefixes from shortest to longest: first the initial item, then add one item on the right each time. |
| `@] F XS` | Nonempty suffixes from longest to shortest: start with the complete input, then omit one more item from the left each time. |
| `@][ W F XS` | Consecutive nonoverlapping blocks from left to right. W is a positive natural width; keep the final short block if there is one. |

An empty sequence makes no callback calls. Block width must be positive even for
empty input. After evaluating operands left to right once, admit element and memory
limits and charge for slice copies before running callbacks. Prefix and suffix
slices copy `n(n + 1) / 2` slots and blocks copy n. Callbacks and outputs use
ordinary runtime budgets.

Use the same payload rules as full windows. Omit the source in unary bodies such as
`totals => @[ +/` and `chunk_totals => @][ 2n +/`. [Sequence
neighborhoods](../examples/tacit/neighborhoods.flx)

Use `@ [` for application to a sequence literal, including when converting 0.47
source. [0.48 converter](migration.md#intermediate-conversion-targets)

## Relational operations

Joins take two row-to-key functions, then the left and right tables. Both keys must
have the same `hash` type.

| Operation | Result |
|---|---|
| `*= keyL keyR left right` | Inner join; pairs `(a,b)` |
| `*? keyL keyR left right` | Left join; pairs `(a,?b)` |
| `df.semi keyL keyR left right` | Left rows with a right match |
| `df.anti keyL keyR left right` | Left rows with no right match |

Pair joins follow left order, then the original order of right matches, including
all duplicate combinations. A left join pairs unmatched rows with absence. Semi and
anti retain each qualifying left occurrence once. Evaluate keys once per row, right
side first. Tuple keys compare componentwise, and absent optional keys can match. An
absent field and an absent row are distinct. Empty results retain the checked
schema. [Join examples](../examples/tables/joins.flx)

`=:` returns a dictionary of groups. `df.agg KEY SUMMARIZE T` groups by KEY, then
calls the curried SUMMARIZE on each key and group table. Groups follow first
appearance and keep row order. Empty output uses the checked schema without calling
the summarizer. [Host limits](implementation.md#runtime-policy) · [Compound-key
aggregation](../examples/tables/aggregation.flx)

| Qualified alias | Equivalent form |
| --- | --- |
| `df.sort KEY T` | `>: KEY T`: sort ascending, retaining order among equal keys |
| `df.concat L R` | `+: L R`: concatenate matching schemas, retaining duplicates |
| `df.take N T` | `[: N T`: take up to N leading rows |
| `df.drop N T` | `:] N T`: discard up to N leading rows |

Use the `df` namespace for these aliases. [Older `table`
imports](migration.md#review-a-migration)

`df.distinct` retains the first occurrence of each comparable full row. `df.union`
does this over left then right rows, using the left schema's field order.
`df.select` builds a table from the callback's closed row type. Named fields
supply selection, order, and renaming. `df.extend` appends nonconflicting columns
of matching height. `df.dropna` keeps rows with a present optional, `df.fill`
replaces absence with a default, and `df.present` removes absences in order. Zero
counts as present. [Set operations](../examples/tables/duplicates.flx) ·
[Nullable data](../examples/tables/missing.flx) ·
[Calibration](../examples/applications/calibration/README.md)

## Actions and typed failure

`?a` represents absence or presence, `a^e` typed failure or success, and `!a` a
suspension. [Type precedence](#types-and-inference)

- `! =>` suspends an indented action. `! ACTION` runs it in an effect context. A pure function can return a suspension such as `print VALUE`.
- `^ =>` evaluates a pure body and wraps its final value in success, including a Result-valued tail.
- `^: ERROR` evaluates the error once and raises it. `^? RESULT` evaluates the Result once, unwraps one success layer or propagates failure. Both exit to the nearest lexical fallible boundary with one common error type. Functions, lambdas, and suspensions start new boundary contexts. Ordinary blocks, pipelines, and recovery arms inherit theirs.
- `^= RESULT =>` passes success through or runs the first matching error arm. Cover all nominal alternatives or use a catch-all. Non-nominal errors require a catch-all. Constructors match by identity and bind immediate payloads in order. Use `_` to discard or a catch-all name to bind the whole error. Duplicate, unreachable, and wrong-arity arms are errors. Returning arms match the success type.

Propagation keeps a diagnostic's origin, and raising creates one. Discarding a
Result fails checking, including in pipelines. A fatal diagnostic stops execution.
Completed effects persist after failures.

### Checked host-action bounds

A root value or directly declared function can bound the host capabilities of its
outer Action. Write `!{file_read} T` for a plain action, `!{file_read}<T^E>` for a
fallible composed action, or `!{file_read}<?T>` for an optional composed action.
`!{} T` states an empty bound. Annotations preserve the action's kind and execution
semantics.

```flux
<< "act"
say(text:s): !{console_output} (()^ioerr) := print text
value : !{} z := act.pure 42z
```

A bound covers one force. A returned suspension has its own requirements when
forced. Bind and ordered action traversal include forcing the callback's result. A
skipped branch may still contribute to the bound.

HIR admission checks the claimed bound against known action flow. Unknown or larger
requirements fail a closed claim. Plain `!T` gives no capability bound. Inspect
admitted bounds in module interfaces or the REPL.

A direct root function can bind a distinct whole row `!{~name} T` on each plain
Action parameter. Its result can union fixed capabilities and these input rows:

```flux
<< "act"
sum(a: !{~left} z, b: !{~right} z): !{~left, ~right} z := @::2 + a b
pending : !{} z := sum (act.pure 17z) (act.pure 25z)
```

At known calls, substitute the admitted argument bounds. An opaque participating
action contributes an unknown requirement. Check the declaration under its
quantified variables, including each possible fixed capability and input row. A
recursive call cannot prove the desired bound on its own.

Parameter rows contain one variable alone, and result variables must bind at a
parameter. Inference of polymorphic action bounds covers direct signatures and known
calls. Requirements may remain unknown for opaque functions and abstract constructor
evidence.

The host still checks grants immediately before each external operation. Skipped or
unforced operations use no grant. [Embedding grants](potestas.md)

### Pure environment and state

Reader uses `env -> a`. Bind supplies the same environment to both stages, and
`local` adapts the environment for an inner computation. State uses `s -> (a, s)`.
Bind passes the returned state to the continuation, and application runs the
function transition before the argument. Both are ordinary pure functions that leave
returned actions suspended.

`s -> ((a, s)^e)` returns no state on failure. `s -> ((a^e), s)` can retain it. Both
stop dependent continuation on failure and preserve completed host effects. [Reader
and State example](../examples/modules/effects/reader-state.flx)

### Explicit transformers for a checked outer context

The source modules provide qualified `pure`, `lift`, `map`, `ap`, `bind`, and
`recover` for `~m[?~a]` and `~m[~a^~e]`. The checker fixes the outer context. The
qualified inner policy skips continuations on inner absence or failure, while the
outer context keeps its own rules. Sequence can retain a failed inner alternative.
Action suspends execution and runs the function side of application first when
forced. `pure` evaluates its input strictly, `lift` changes the payload without
forcing, and qualified Result recovery can change the error type. Fatal diagnostics
still stop execution.

Unqualified symbolic bind selects the outer context on these nested types. Use the
nominal wrappers to select a transformer policy symbolically. [Qualified transformer
examples](../examples/modules/effects/transformers.flx)

#### Nominal transformer policies

OptionalT and ResultT wrap `~m[?~a]` and `~m[~a^~e]`. Their constructor identity
fixes the outer head and ResultT's inner error type. Bind preserves that error type,
and qualified recovery can change it. [Nominal transformer
examples](../examples/modules/effects/nominal-transformers.flx)

ReaderT reuses the same immutable environment in both phases. StateT threads the
successful next state. The placement of Result determines whether a failed
computation returns a state as well. WriterT carries an explicit log. [Nominal
environments](../examples/modules/effects/nominal-environments.flx) · [Reader and
State ordering](../examples/modules/effects/reader-state-order.flx)

| Nominal wrapper | Map `@:` | Introduction `@1` | Application `@::` | Bind `@>>` |
| --- | --- | --- | --- | --- |
| OptionalT | Base Functor | Base Applicative | Base Monad | Base Monad |
| ResultT | Base Functor | Base Applicative | Base Monad | Base Monad |
| ReaderT | Base Functor | Base Applicative | Base Applicative | Base Monad |
| StateT | Base Functor | Base Applicative | Base Monad | Base Monad |
| Compose | Functor on both heads | Applicative on both heads | Applicative on both heads | Not registered |
| WriterT | Qualified operations only | Qualified operations only | Qualified operations only | Qualified operations only |

For a polymorphic class qualification, every operation of the class must be
available. OptionalT and ResultT application runs the function side first and skips
the argument on inner absence or failure. StateT runs the argument with the state
from the function. Compose applies through both underlying contexts independently.
[Nominal instances](#nominal-contextual-instance-declarations) · [Compose
example](../examples/modules/effects/composition-demo.flx)

WriterT's qualified operations take an explicit monoid for the log and combine the
preceding log before the following one.

Use the qualified unwrap or run operation to expose an underlying Action. Inside an
effect context, each explicit `!` repeats its effects.

### Combined fallible actions

`!^ =>` constructs a suspended `!(a^e)`. It runs on explicit force or as the final
entry. A value tail supplies success without flattening. With no tail, success is
unit.

A bare `! ACTION` at the body margin is a statement, including at the end. It
accepts unit or propagates failure from `()^e`. Bind or handle non-unit success.
Group `(! action)` to return its value. In an ordinary `! =>` body the final
expression returns its value directly. The statement shorthand applies only at the
fallible body's margin. Explicit raises, propagation, and recovery retain their
normal scope.

Convert different error types explicitly. An unconstrained error type defaults to
unit. The first propagated failure keeps its origin, skips later statements, and
preserves completed effects. [Fallible actions](../examples/io/fallible-actions.flx)
· [Array script](../examples/mathematics/array-tacit-script.flx)

The final entry exits with status 0 for unit, or with a natural status 0–255,
directly or inside success. Uncaught failure exits 1 and writes a diagnostic to
stderr. Recovered errors produce no terminal diagnostic.
[Stdin](../examples/io/streams.flx) · [Optionals](../examples/library/optionals.flx)

## Source modules and native namespaces

Import a native namespace with `<< math : alias` or its quoted spelling. Quote
source paths, as in `<< "./geometry.flx" : geometry`. A valid native name or source
basename supplies the default alias. Source imports take relative `.flx` paths,
including dot and parent segments, resolved from the importing file's canonical
directory.

Export names with `>> first second third` or `>> (first, second, third)`. Public
callables require complete signatures, and values require annotations. Public
nominal types expose their schema or alternatives. Exported interfaces cannot expose
private nominal types. Call exported function values with `@` or `@@`. Discovery
supplies names and arities before parsing the importer. Linking precedes type
checking. Qualify public members with the import alias and export transitive names
explicitly.

A module can wrap a native operation in its own public declaration:

```flux
<< math : m
>> root

root : q -> r => m.sqrt
```

Modules are identified by canonical path. A cycle diagnostic includes its import
chain. Dependencies have no script entry. Shared dependencies keep one nominal
identity and run their initializers once per execution, in dependency order before
the root entry. Checking runs no initializers or actions. Diagnostics use original
file coordinates. Native imports expose error constructors, such as CSV's `fileerr
e` and `lin` and `num` alternatives. The prelude supplies `ioerr`.
[Geometry](../examples/modules/geometry/demo.flx) ·
[Transformations](../examples/modules/transformations/demo.flx) · [Linear algebra
errors](#linear-algebra)

## Standard library and host

The tables list fixed operands in call order. Use `flux doc` for the registry index
and `flux doc NAME` for an operation, symbol, or namespace.
[Registry](../src/core/registry/mod.rs) · [Data frames](#relational-operations) ·
[Mathematical library maintenance](mathematica.md)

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

Print appends a newline. File operations use the working directory and host
permissions. Reads require bounded regular UTF-8 files and writes create a new file.
`exists` returns false on a missing path. `fs.ls` sorts basenames and rejects
non-Unicode names. `fs.mkdir` creates one level. Base and join manipulate path text
and confer no filesystem guarantee.

`sys.args` reads arguments after CLI `--`, `sys.env` distinguishes absence from
invalid text, and `sys.pid` returns the process ID. `io.readln` strips LF and any
preceding CR, retaining a bare final CR. EOF is absence and a blank line is present.
Invalid UTF-8 or over 1 MiB is an error, and an oversized read may leave data on the
line.

Import `clock` for suspended observations. Each force reads the host's clock anew.
`clock.now` gives signed nanoseconds from the Unix epoch and may jump.
`clock.monotonic` gives nonnegative nanoseconds. Compare ticks from the same host
origin for elapsed time. Host resolution can be coarser than a nanosecond. A host
can simulate or decline observations, and a restricted host requires a clock grant.

`ioerr` alternatives `missing s`, `denied s`, `exists s`, `readerr s`, `writeerr s`,
and `encoding s` carry the operation's subject, such as a path or variable name.
Rust hosts can supply file input, buffered stdin, arguments, and a print sink. File
writes, directories, and process metadata use native services. Quota exhaustion is
fatal. [File example](../examples/io/files.flx) ·
[Arguments](../examples/io/arguments.flx) · [Runtime
limits](implementation.md#runtime-policy)

### Mathematics (Mathesis)

Import `math`, `poly`, or `num` for the qualified operations below.

#### Elementary and special functions

`math.pi`, `math.e`, and `math.tau` are nullary real constants. A function without a
shown operand list takes one X.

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

Exponential, logarithmic, trigonometric, and special functions take and return
finite `r`, with a numeric argument for `sqrt` and a natural degree for `root`.
Convert exact variables explicitly. Unsuffixed integers can infer a real type.
Domain and nonfinite failures are diagnostics, and underflow may round to zero.

Eligible unary and binary functions, including their references, lift over sequences
and broadcast over arrays. Constants, `math.div`, `math.quantize`, `factor`,
`divisors`, and `modpow` do not lift implicitly.
[Wave sampling](../examples/mathematics/waves.flx) ·
[Multidimensional math](../examples/mathematics/multidimensional-math.flx) ·
[Broadcasting](#elementwise-operations-and-broadcasting)

`math.sqrt_checked X`, `math.ln_checked X`, `math.log_checked BASE X`, and
`math.exp_checked X` return `r^numerr` over the corresponding scalar domains. Domain
errors and nonfinite results return `range`. Finite underflow can yield zero.
Operand, cancellation, and resource diagnostics remain fatal. To apply over a
sequence, use `@:` to keep each outcome or `@>/` to stop at the first typed failure.

#### Exact integer functions

| `math` members | Scalar contract |
| --- | --- |
| `gcd X Y`, `lcm X Y` | Take signed integers; return nonnegative exact naturals. Both give zero for (0,0). |
| `fact N`, `choose N K`, `perm N K` | Factorial, binomial coefficient and ordered selections on naturals. `fact 0` is 1; `choose` and `perm` are zero when K > N. |
| `modpow BASE EXP MOD`, `isqrt N`, `fib N` | Modular power, floor square root, and Fibonacci number (F₀=0, F₁=1), all on naturals. Modulus zero is invalid. |
| `prime N`, `factor N`, `divisors N` | Exact primality is Boolean (false for 0 and 1); factors and positive divisors are sorted sequences of naturals. Factors repeat with multiplicity. Zero is invalid for those two sequence operations; at 1 the outputs are `[]` and `[1]`. |

Exact operations give a resource diagnostic when proof, search, or representation
budgets run out. The implementation allows 100,000 factors per combinatorial product
and 4,000,000 weighted work units per modular power or primality/factor search.
Factor and divisor lists obey collection limits, and divisors allow 64 MiB of
integer data. One lifted invocation shares 4,000,000 work units and 64 MiB of wide
results. [Exact-bit policy](implementation.md#runtime-policy) · [Integer
functions](../examples/mathematics/integer-functions.flx)

#### Polynomials

Store polynomial coefficients in ascending degree in a homogeneous numeric sequence
or rank-one array. `[a b c]` means a + bx + cx². Coefficient operations ignore and
remove trailing zeros. The length-zero carrier represents zero. Binary coefficient
operations require the same carrier, and coefficients and points must share a
numeric domain.

| Operation | Contract |
| --- | --- |
| `poly.eval CS X` | Evaluate by Horner's rule. A scalar point gives a scalar. A sequence gives a sequence; dense points keep their exact logical shape, including rank zero and empty axes. |
| `poly.add A B`, `poly.sub A B`, `poly.mul A B` | Coefficientwise addition and subtraction or full Cauchy convolution, preserving the coefficient carrier. Natural subtraction retains its usual underflow diagnostic. |
| `poly.deriv CS`, `poly.integ CS` | Differentiate, or integrate with constant zero, preserving the coefficient carrier. Integration of exact inputs returns rational coefficients; real input stays real. |
| `poly.degree CS` | Return the optional natural degree; zero has no degree. |

Evaluate points in logical order. Horner steps multiply then add, and the first
failure aborts the batch. Convolution takes all coefficient pairs in ascending
order, left index outermost, accumulating from zero. It returns the full Cauchy
product. Each coefficient input represents one polynomial.

Limits include the active collection limit, 1,000,000 convolution pairs, 4,000,000
weighted work units and 64 MiB of retained wide output. A Horner batch shares its
work allowance. [Polynomials](../examples/mathematics/polynomial-operations.flx)

#### Bounded numerical methods

These scalar methods return `r^solvererr` and accept pure `r -> r` callbacks. The
closed options record `.{ tol:r, max:n }` takes a positive finite tolerance and a
positive `max` up to 100,000 root updates or quadrature samples, independent of
evaluation fuel.

| Operation | Contract |
| --- | --- |
| `num.bisect F LO HI OPTS` | Find a root in an ordered sign bracket. Return an exact sampled zero or stop when half the bracket width is within tolerance. |
| `num.newton F DF X OPTS` | Iterate from X using F and its derivative DF. Stop when the absolute residual is within tolerance; a zero derivative prevents an update. |
| `num.integrate F LO HI OPTS` | Adaptive Simpson quadrature with an error estimate. Reversing bounds negates the result; equal bounds give zero without sampling. |
| `num.interp XS YS X` | Linear interpolation on at least two paired real samples. XS must be strictly increasing; X must be inside the sampled interval. |
| `num.diff F X STEP` | Central difference on the actual rounded endpoints X ± STEP. STEP must be positive and yield two distinct points around X. |

`solvererr` reports `badparams` for invalid inputs, `badbracket` for sign brackets,
`singular` for singular updates, `nonfinite` for nonfinite arithmetic, `noconverge`
for exhausted root updates, and `budget` for exhausted samples or oversized `max`.
Successful estimates have no certified root or error bound. Fatal callback
diagnostics stop evaluation. [Root
finding](../examples/mathematics/numerical-roots.flx) ·
[Integration](../examples/mathematics/integration.flx)

### Linear algebra and complex numbers (Algebra)

Import `lin` for linear algebra or `cx` for complex functions.

#### Linear algebra

A and B are dense arrays in the same domain t of `n`, `z`, `q`, `d`, or `r`. Use
`:q` or `:r` to align explicit domains. Annotate ambiguous determinant, solve, or
inverse inputs. Rank and dimensions are checked at runtime, with no broadcasting.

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

Except for `lin.eye`, the operations return success or `linerr`. Errors include
`badshape` for invalid rank or dimensions, `singular` for LU, solve, or inverse,
`nonposdef` for Cholesky symmetry or definiteness, `rankdef` or `badtol` for rank or
tolerance, `nonsymmetric` for asymmetric spectrum input, `badrange` for invalid
spectrum ranges or counts, `nonfinite` for nonfinite intermediate or output, and
`noconverge` for exhausted iterations. Resource and cancellation diagnostics remain
fatal.

Exhaustive matches on older `linerr` constructors must also cover `nonsymmetric` and
`badrange`. Where both namespaces are imported, shared bare constructors identify
`solvererr`. Use qualified `lin.singular` or `num.singular` to distinguish them.

Integral determinants use Bareiss elimination. Rational and decimal determinants and
exact rank, solve, and inverse use exact elimination. Real rank, LU, solve, and
inverse divide pivot magnitudes by the largest absolute input entry and compare with
ε × max(1, rows, columns), where ε is binary64 machine epsilon. Real determinant
tests computed zero pivots. Least squares tests the QR diagonal relative to the same
input scale against TOL. Cholesky compares stored entries for symmetry and requires
positive pivots above the default relative tolerance on their original diagonal.
Approximate rank tests are numerical estimates.

The empty square has determinant one and trace zero. Empty matrices have rank zero.
Empty vectors and zero-volume matrices have zero norm. Inverse, power, QR, and least
squares keep their specified output shapes. [Exact
systems](../examples/mathematics/linear-systems.flx) ·
[Factorizations](../examples/mathematics/matrix-factorizations.flx) · [Least
squares](../examples/mathematics/least-squares.flx)

#### Symmetric real spectra

Dense spectrum operations take a real square matrix of shape `[m m]`. The stored
entries must equal their reflections. Indefinite, singular, zero, and
repeated-eigenvalue matrices are valid. Convert exact inputs to real explicitly.

The range forms check matrix shape, then `1 <= LO <= HI <= m`, then symmetry.
Failures in that order return `lin.badshape`, `lin.badrange`, or `lin.nonsymmetric`.
All operands evaluate first. Output shapes are `[m]` and, when requested, `[m m]`
for the full spectrum, or `[k]` and `[m k]` for k selected indices. The empty square
gives only the full shapes `[0]` and `[0 0]`.

Eigenvalues are approximate, ascending, and retain multiplicity. Numerically
orthonormal eigenvector columns correspond to values in order. Signs and bases
within repeated eigenspaces can vary. A partial selection within a repeated
eigenspace covers only the selected columns. Compare results using residuals and
orthogonality.

Dense routines reduce to tridiagonal form and solve the requested positions there.
Dense reduction still takes up to cubic work and quadratic storage. For example, the
28 × 28 interior Hamiltonian grid yields a 784 × 784 matrix, exceeding the default
element and work limits even for six eigenvalues. Its spectrum describes the
discretized matrix. [Spectrum oracle and `--full` workload](../tests/oracles/spectrum_oracle.py)

**Matrix-free approximation.** `lin.eigsh_apply N K F OPTS` takes `F: array[r] ->
array[r]` representing a symmetric linear map on length-N vectors. The solver
validates each output's rank and length. Symmetry and linearity are requirements on
the supplied map. Use this closed options record: `.{ basis:n, max_restarts:n,
tolerance:r }`.

- `1 <= K <= N`, `min(2,N) <= basis <= min(256,N)`, and
  `max_restarts <= 256`. Invalid counts return `lin.badrange`.
  Zero restarts allows the first attempt for each pair.
- A positive finite `tolerance`; an invalid tolerance returns
  `lin.badtol`. Configuration is validated before F is called.

Restarted Lanczos with reorthogonalization returns K ascending candidate values
`[K]` and numerically orthonormal vector columns `[N K]`. Each residual in
`residuals:[K]` is the Euclidean norm of `F(v_j) - lambda_j * v_j`. Accept a pair if
its residual divided by `max(1, abs(lambda_j))` is at most `tolerance`. `iterations`
counts all applications of F, including residual checks. This normalization can make
near-null modes of mixed-scale operators difficult to converge.

Residuals measure the returned pairs. They cannot identify a particular
eigenvalue index, bound that eigenvalue's error, or rule out unseen subspaces.
Use the dense range operations for index-based selection. Invalid callback shape yields
`lin.badshape`, nonfinite solver arithmetic yields `lin.nonfinite`, and too few
accepted pairs yields `lin.noconverge`. Fatal callback, cancellation, and host
budget diagnostics remain fatal. Basis, results, work, and iterations use the
ordinary host limits.

#### Batched mathematics with rank cells

`@:[2] lin.det A` returns a Result for each trailing matrix, such as `array[z ^
linerr]` for integer input. `@:[1] stat.mean A` returns an Optional per vector. A
zero-width vector is an existing cell with mean `?0`, while an empty frame has no
cells. Use `arr.axes` to move other axes to the end.

Rank mapping visits the frame in order and returns boxed cell results. To stop on
the first typed error, traverse logical cell views with `@>/` in the Result context,
then use `arr.stack` with the declared cell shape, including for empty frames.
Traversing a previously mapped array cannot skip callbacks that already ran.

The batched demo includes inverse, matrix-right-hand-side solve, and thin QR
wrappers. Its solve requires identical frames. [Batched
demo](../examples/mathematics/batched/demo.flx)

#### Reusable real linear solvers

For several right-hand sides with one real matrix, construct a solver once and call
`@ solver rhs`. Each factory returns `(array[r] -> array[r]^linerr)^linerr`, with a
separate Result for each application.

| Factory | Construction check and retained factor |
| --- | --- |
| `lin.lu_solver A` | Square nonsingular real matrix; checked partial-pivot LU and its permutation. The solve uses `lin.solve`'s real triangular substitution. |
| `lin.qr_solver TOL A` | Real m × n matrix with m ≥ n and full column rank at 0 < TOL < 1; packed Householder reflectors and R. Subsequent solves minimize the residual in the same sense as `lin.lstsq`, without forming Q. |
| `lin.cholesky_solver A` | Symmetric positive-definite real square matrix; checked lower Cholesky factor. Subsequent solves use L and its transpose. |

Views are accepted. A right-hand side is a vector with the original row count or a
matrix with that many rows and one right-hand side per column. Output has one entry
or row per input matrix column and keeps the right-hand side rank. Empty shapes
follow the same rules. Convert exact inputs to real explicitly.

The factories construct immutable checked factors. Aliases share those factors, and
each call reserves its own scratch and pays for its substitutions. Both construction
and application return typed numerical failures. Cancellation and resource
diagnostics are fatal. [Retained-factor tests](../tests/data/factorisatio.rs) ·
[Benchmark suite](../benchmarks/README.md)

#### Complex arithmetic

`cx.make REAL IMAGINARY` supplies both real components. `:cx X` converts an exact or
real value with positive imaginary zero and preserves both components on complex
input. It lifts one level, preserving length and every axis. Complex values use
explicit construction, with no literal suffix or implicit promotion.

`cx.re`, `cx.im`, `cx.abs`, and `cx.arg` return real components, magnitude, or
principal argument. Argument uses `atan2(im,re)` in radians, including signed zeros.
`cx.conj` returns `cx`. These direct scalar calls lift one level, so `cx.make [3r
5r] 4r` reuses the imaginary part. References stay scalar.

Matrix and vector operations require dense `array[cx]` at the stated ranks and
return `linerr` on typed failure.

| Form | Success type and contract |
| --- | --- |
| `cx.dot A B` | `cx`. Hermitian inner product of equally long rank-one vectors: conjugate the left element before each product. |
| `cx.mul A B` | `array[cx]`. Ordinary rank-two matrix product, without conjugating either input. Output shape is the left row count followed by the right column count. |
| `cx.adjoint A` | `array[cx]`. Transpose a rank-two array and conjugate each cell, including flipping the imaginary zero's sign. |

Contractions multiply then add along the shared axis in ascending order from
`cx.make 0r 0r`. Each scalar operation rounds and checks finiteness separately. An
empty sum returns the starting zero. Shape mismatches give `lin.badshape` and
nonfinite intermediates give `lin.nonfinite`. Resource and cancellation diagnostics
are fatal. Import `lin` to qualify error constructors in patterns. [Hermitian
products](../examples/mathematics/hermitian-products.flx)


The four arithmetic operations take complex operands and lift one level over
sequences or arrays. Addition and subtraction round as binary64. Multiplication and
division round each final component once, using positive exact zero. Division by
zero and nonfinite results are fatal. Equality compares components and ignores zero
sign. Complex values do not satisfy `ord`, `hash`, or real/exact `num` and need
explicit encoding for CSV or JSON. [Complex
rotations](../examples/mathematics/complex.flx)

The analytical operations use finite binary64 values and principal branches:

| Form | Result |
| --- | --- |
| `cx.sqrt Z` | Principal square root with nonnegative real part. |
| `cx.root N Z` | Principal root of positive natural degree N; degree one is identity and degree two is `cx.sqrt`. |
| `cx.polar R THETA` | `R cos(THETA) + i R sin(THETA)` for real signed R and angle in radians. |
| `cx.exp Z` | Complex exponential. |
| `cx.ln Z` | Principal logarithm, with imaginary part `cx.arg Z`. |
| `** Z N` | Complex base to a natural power, including identity at exponent zero. |

On the negative real axis, the imaginary zero's sign selects the side of the branch
cut for roots and logarithms. Log of zero, degree zero, and nonfinite results are
fatal. Complex `**` uses checked repeated squaring, rounding and validating each
product before the next. It lifts one level with a complex base and a natural
exponent.

### Statistics, probability and inference (Statistica)

Import `stat`, `dist`, `rng`, `reg`, or `infer`. Checked distribution, sampling,
fitting, and inference return `T^staterr` unless specified. The alternatives are
`badparams`, `badshape`, `rankdef`, `undefined`, `range`, `nonfinite`, and
`noconverge`. Import `stat` to qualify error patterns. Resource exhaustion is fatal.

#### Descriptive statistics and ordered series

Numeric samples are homogeneous sequences or rank-one arrays in logical order.
Paired inputs and weights match type and length. Project a table column first.
Quotient statistics return `q` for exact inputs and `r` for reals. Standard
deviation, correlation, skew, and excess kurtosis return approximate values in both
cases.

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

Minima, maxima, and shifts preserve the value domain. Modes and frequencies support
equality-comparable values, including text. Scale and standardize return optional
real sequences. Normalize returns an optional sequence in the quotient domain.
Weights must be nonnegative, and zeros are skipped. Weighted quantiles take the
first positive-weight sorted item reaching P times total weight, including the
minimum at zero. Percentages and probabilities are `q` for exact samples and `r` for
real ones. Invalid probabilities, widths, or pair lengths are errors. Optional
statistics give absence for empty, insufficient, or zero-denominator samples. Handle
missing values explicitly. [Exact
summaries](../examples/statistics/exact-summary.flx)

`stat.cumsum` emits one prefix per item. Exact inputs, including decimals, yield
`[q]`. Real inputs accumulate exact dyadic values and round each emitted prefix
independently. Thus `[1e16r 1r -1e16r]` ends at `1r`. With
[`df.cumsum`](#deferred-queries-and-table-analytics), ordered scalar addition rounds
at each step and gives `0r`.

#### Shared descriptive summary

`stat.describe X` accepts samples of the same type as `stat.mean`. It returns fields
`count`, `mean`, `variance`, `sd`, `min`, `max`, `q1`, `median`, and `q3` in that
order. Count is natural. For exact inputs the other fields are optional rationals
except `sd`, which is an optional real. For real inputs they are all optional reals.
Moments use the population convention. Quartiles and median interpolate at `(count -
1) p` for `p = 1/4, 1/2, 3/4`.

Empty input gives count zero and absent summaries. A finite nonempty sample yields
every field or fails as a unit on a representation or resource limit. Exact moments
use checked centered arithmetic. Real moments combine exact dyadic samples before
rounding, and ordered fields reuse a stable ordering.

Use the result as a grouped summary, as in `=:/ .desk (stat.describe .exposure)
ledger`. [Aggregation order](#shared-key-joins-and-grouped-summaries)

#### Statistical compatibility operations

These spellings retain their original domains, arithmetic, and resource behavior.
For new code, use the corresponding `stat` operation.

| Compatibility spelling | Retained contract | Preferred for new code |
| --- | --- | --- |
| `avg`, `stat.avg`, `stats.mean`, `stats.avg` | Mean of an exact numeric sequence, returning `?q` | `stat.mean` |
| `med` | Median of an exact numeric sequence, returning `?q` | `stat.median` |
| `var` | Population variance of an exact numeric sequence, returning `?q` | `stat.var` |
| `sd`, `stats.sd` | Population standard deviation of an exact or real numeric sequence, returning `?r` with the historical computation | `stat.sd` |
| `pct`, `stat.pct`, `stats.pct` | Exact percentage in [0,100] and exact numeric sequence, returning `?q` using linear interpolation at zero-based `(length - 1) * P / 100` | `stat.percentile` |

These compatibility operations give absence for empty samples. `statistics` exposes
the same names as `stats`. Use `stat.cor` for Pearson correlation. Bare `cor`,
`stats.cor`, and `statistics.cor` are recognized but unavailable.

When moving from `pct` to `stat.percentile` on an exact sample, pass a rational
percentage, as in `stat.percentile (:q 25n) xs`. For `[10000000000000000r
10000000000000002r]`, historical `sd` yields `?1 1.4142135623730951` and `stat.sd`
yields `?1 1` using exact dyadic accumulation. [Migration
review](migration.md#review-a-migration)

#### Distributions and random streams

Distribution constructors return an opaque `distribution^staterr`. The continuous
real constructors are `normal MEAN SD`, `uniform LO HI`, `exponential RATE`, `gamma
SHAPE SCALE`, `beta ALPHA BETA`, `t DF`, `chisq DF`, and `f DF1 DF2`. Scale, rate,
shape, and degrees of freedom are positive. Uniform requires LO < HI.

Discrete constructors are `duniform LO HI` with inclusive signed bounds, `bernoulli
P`, `binomial N P` with natural N, `poisson RATE`, and `geometric P`. Probabilities
are real in [0,1]. Geometric requires P > 0 and counts trials from one. Poisson
admits zero rate. Discrete uniform magnitudes and cardinality and binomial trial
counts are bounded by 2^53−1.

`dist.pdf D X` returns a density or discrete mass, and `dist.cdf D X` and `dist.sf D
X` return P(Y ≤ X) and P(Y > X). `dist.quantile D P` takes a real probability in
[0,1]. Its discrete result is the least support point reaching P, or the lower
endpoint at zero. The fixed-width exact check for indistinguishable binary64 tails
is limited to supported cases. Mean, variance, probabilities, and quantiles return
`r^staterr`. Missing moments and singular densities return `undefined`. Infinite
endpoints return `range`. Iterations and searches charge work and the host iteration
limit.

The point argument can also be a strict real sequence or dense array. Decode D once
and visit points in logical order. A batch returns one `[r]^staterr` or
`array[r]^staterr`, preserving the carrier and shape. The first failure stops it
without a partial result. Each point gets the scalar iteration limit, and the batch
pays work for visits and calculations. Convert exact numbers and collect streams
explicitly.

`rng.seed SEED` takes a 64-bit natural and returns `rngstate^staterr`. Version 1
uses fixed-step SplitMix64 for reproducible, noncryptographic draws. `rng.derive R LABEL` takes a
64-bit natural label and leaves R reusable, with no guarantee of disjoint streams.
Draws return the value and successor state in a Result, except `rng.real R` returns
the pair directly with a uniform real in [0,1).

| Draw | Value component |
| --- | --- |
| `rng.uint R N` | Uniform one-based index from 1 through N |
| `rng.perm R N`, `rng.indices R N K REPLACE` | Permutation of 1 through N, or K sampled one-based indices, with replacement when REPLACE is true |
| `rng.shuffle R X`, `rng.pick R K REPLACE X` | Shuffled sequence, or K sampled input values |
| `rng.bootstrap R N K B` | B with-replacement index samples of size K from 1 through N |
| `rng.sample R D` | Distribution draw via its quantile at a uniform probability strictly between zero and one |
| `rng.samples R D SHAPE` | A dense real array from successive draws, with natural dimensions in SHAPE |

`rng.samples` checks the shape and reserves output before drawing. Draws and
successor match repeated `rng.sample` in row-major order. Zero volume returns the
starting state, while rank zero draws once. Failure returns no array or successor.
Every draw depends on explicit state, and the original state remains reusable.
[Distributions and streams](../examples/statistics/distributions-and-streams.flx) ·
[Grids and resampling](../examples/statistics/probability-grids.flx)

#### Regression and inference

`reg.ols X Y TOL`, `reg.multiple X Y TOL`, and `reg.wls X Y W TOL` use a real design
matrix and response vector, with a real weight vector for WLS. Include an intercept
column explicitly. `reg.simple` takes a vector predictor and adds an intercept. QR
requires full column rank at a relative tolerance 0 < TOL < 1. Weights must be
nonnegative. Zero-weight rows contribute neither to the fit nor to residual degrees
of freedom. `reg.olswith TOL X Y` puts configuration first.

The success row holds real arrays `coef`, `fit`, and `resid`, naturals `rank` and
`df`, and real `rss`. Optional real `r2` is absent when total variation is zero.
Optional real array `se` is absent when residual degrees of freedom are zero.
[Regression example](../examples/statistics/regression.flx)

Inference takes explicit real sequences. `infer.meanciwith LEVEL X` and
`infer.meanci X LEVEL` give a Student-t mean interval with LEVEL strictly between
zero and one. `infer.ttest X MEAN ALT`, `infer.welch X Y ALT`, `infer.paired X Y
ALT`, and `infer.corr X Y ALT` return `.{ stat:r, p:r, df:r }` on success. ALT is −1
for lower, 0 for two-sided, or 1 for upper. Paired uses X−Y, and correlation uses
Pearson's t statistic. `infer.chisq OBSERVED EXPECTED` is an upper-tail
goodness-of-fit test. Require positive expected counts, nonnegative observed counts,
and totals within 1e-12 relative.

`infer.bootstrap R B LEVEL F X` calls pure `F:[r]->r` once on each of B
with-replacement resamples of nonempty X in stream order. It returns
`((lo,hi),rngstate)^staterr` with percentile bounds. Fatal callback errors stop
execution. [Inference example](../examples/statistics/inference.flx)

### Numerical execution inspection

`flux plan FILE` lists checked numerical candidates, dependencies, and
materialization boundaries. Runtime shapes and layouts determine final eligibility.
[Plan example](../examples/mathematics/numerical-plans.flx) · [Numerical
schedules](implementation.md#numerical-execution-plans)

### Lazy sequences and bounded batches (Fluxus)

Import `stream` for immutable typed plans of type `stream[a]`. Construction checks
operands and limits. Only a terminal operation starts a fresh pull traversal.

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

`:[] A` on a dense array ravels it in logical order, including views. `:[] S` on a
stream collects it. Write `: []` when the delimiter and empty sequence are separate.

On streams, `@[] N F S` maps over full windows and `@][ N F S` maps over batches,
including a final nonempty partial batch. Each builds the corresponding width stage
followed by `stream.map`. Use `.` to keep each slice. A window requests N upstream
items for the first full window and one per later window. The cursor tracks a ring
and copies immutable slots for each result. A downstream zero limit makes no
requests or ring allocation.

Each terminal run gets its own cursor state. Pulls follow demand without prefetch or
length-based reordering. Returned actions stay suspended, and plans are opaque to
printing, comparison, and hashing. The implementation admits 128 stages or
composition edges per path and 4,096 expanded source and stage occurrences, counting
shared plans per pull position. A dynamic child has its own occurrence bound and
must fit the remaining path depth. Runtime can reuse retired cursor slots within the
4,096-row limit.

A streaming fold can consume more items than fit in a materialized sequence. Bound
open plans with finite downstream demand or a stopping predicate. `drop` alone
leaves them open. A false `takewhile` closes its upstream, and a downstream batch
can still flush a partial group. Downstream limits suppress undemanded scan seeds.

For file-backed effects, use the separate Arrow IPC stream folds. [Lazy
sequences](../examples/basics/lazy-sequences.flx) · [Composed
streams](../examples/basics/stream-composition.flx) · [Arrow
folds](#arrow-ipc-and-parquet)

### Operand-order compatibility

`reg.olswith TOL X Y`, `infer.meanciwith LEVEL X`, and `stream.foldwith F SEED S`
place configuration and callbacks first. The original spellings retain their operand
order and first-class signatures.

To migrate expressions without changing evaluation or capture order, bind operands
in the original order before the new call:

```text
result := =>
    seed := SEED_EXPR
    callback := CALLBACK_EXPR
    source := SOURCE_EXPR
    stream.foldwith callback seed source
```

Bind X, Y, then TOL for regression, or X then LEVEL for the mean interval. If
changing a first-class reference, update its annotation and callers together.

### Deferred queries and table analytics

`query.from TABLE` captures an immutable table as `query[Row]`. `query.select`,
`query.filter`, `query.sort`, `query.limit`, and `query.distinct` build stages
without running callbacks. Use `?: F Q` for filter and `>: F Q` or `<: F Q` for
stable ascending or descending sort. `query.sort F DESC Q` takes a Boolean
direction. Deferred joins take two key functions and two plans. Aggregate uses the
curried `df.agg` contract. `query.window F Q` calls F with the whole table and pairs
one returned value with each original row. `query.reshape F Q` defers a whole-table
transform with a checked result schema.

`query.run Q` and `#: Q` materialize the plan. A limit still evaluates upstream
stages and propagates their failures. `query.profile Q` or `df.profile Q`
materializes once and returns `plan`, `rows`, logical `work`, and `table`.
`query.explain Q` or `df.explain Q` describes the plan without running it.

`df.right LF RF L R` uses an optional left row and emits pairs in right order, then
left match order. `df.full` makes both sides optional, emits left rows with matches
in right order, and appends unmatched right rows. Equijoins compare composite keys
structurally, match absent keys, and evaluate right keys before left keys. `df.cross
L R` checks total size first and emits pairs left-major. `df.asof LF RF DIR TOL L R`
requires nondecreasing same-type numeric keys. DIR is −1 backward, 0 nearest, or 1
forward. TOL is an optional nonnegative inclusive distance in the key domain.
Backward picks the last eligible duplicate, forward the first, and nearest ties pick
backward. Output follows left order with optional right matches.
[Resampling](../examples/tables/resampling.flx)

Native grouped operations return `key` and `value` in first-appearance order.
`df.countby KEY TABLE` counts rows; other reducers take a value selector
between KEY and TABLE: `ndistinctby`, `sumby`, `prodby`, `meanby`,
`medianby`, `quantileby`, `varby`, `sdby`, `minby`, `maxby`, `firstby`,
`lastby`, `allby`, `anyby`, `covby`, and `corby`. `quantileby` takes
probability first; `covby` and `corby` take two value selectors. Statistical
summaries follow `stat`'s exactness, optional and population contracts. Keys
run before value selectors; a group's values are read in source order, first
selector before second for each bivariate pair.

`df.rownum`, `df.rank`, and `df.denserank` take partition and order callbacks, then
the table. Positions start at one, and only `rank` leaves gaps on ties. `df.lag` and
`df.lead` also take a leading count and a value selector after the order callback.
Positions beyond the partition give absence. `df.cumsum` takes partition, order, and
value callbacks. It adds from zero in stable partition order with ordinary scalar
rounding, preserves the numeric domain including decimal scale, and returns `[]` on
empty input. `df.rollmean` adds a leading positive width, yielding absence before
the first complete trailing window. Results are sequences in original row order.
Sorting within partitions is stable, with absent keys first and nested optionals
intact. [Deferred observations](../examples/tables/deferred-observations.flx) ·
[Exact prefix accumulation](#descriptive-statistics-and-ordered-series)

`df.explode F TABLE` expands each sequence returned by F into pairs with the
original row. `df.unpivot F TABLE` takes a sequence of name/value pairs per
row and emits positional triples of original row, name and value.
`df.pivot KEY LABEL VALUE TABLE` emits one row per key with a typed
dictionary `cells`. LABEL returns text; duplicate key/label pairs are errors
and unobserved labels are absent on lookup. `df.schema T` lists ordered
names and type spellings. `df.describe T` adds row and missing counts and
an optional numeric mean displayed as text for heterogeneous columns.

### Arrow IPC and Parquet

Import `arrow` or `parquet` for suspended reads and writes. `read PATH` needs a
contextual `!(#Row^dataerr)` with a closed nonempty named schema. `write PATH TABLE`
returns `!(()^dataerr)` and publishes only a complete new file.

The formats are uncompressed little-endian Arrow IPC file or stream input (file
output), and uncompressed Parquet with plain/RLE pages and no dictionary
encoding. Supported scalars are
Booleans, 64-bit integers, finite binary64, UTF-8 strings, and Unicode scalar
characters. Lists, named structural records, and nested validity preserve absence.
Dense arrays store dimensions and row-major cells. Wide integers, rationals,
decimals, and other unsupported values yield typed data errors. Format and batch
limits apply in addition to host limits. [Host
budgets](implementation.md#runtime-policy)

Ordinary reads buffer a bounded snapshot. `arrow.fold PATH SEED F` instead returns
`!(A^dataerr)` and passes each nonempty IPC stream batch to pure `F:A -> #Row -> A`
once in source order. A callback fault stops evaluation at that batch.

`arrow.fold_until PATH SEED F` uses `F:A -> #Row -> (A,b)`. After each decoded
nonempty batch, true requests another batch and false keeps the updated accumulator
and closes the reader immediately. The unread suffix is neither read nor validated.
The current frame and opening size limit still apply. An empty stream returns SEED
after normal end validation. Each force reopens the input and uses the original
seed. Demanded I/O and format errors are typed. Callback faults, quota exhaustion,
and cancellation are fatal.

Incremental input here is limited to Arrow IPC stream folds. Queries operate on
materialized tables.

### CSV

`csv.read PATH` constructs `!([[s]]^csverr)` or a typed `!(#row^csverr)` in a
supported closed named context. `csv.write PATH TABLE` constructs `!(()^csverr)` for
supported named columns. The `io.read_csv` and `io.write_csv` aliases take the same
arguments.

`csv.decode TEXT` requires a closed named table success type and returns
`#row^csverr`. `csv.encode TABLE` returns `s^csverr`. Both are pure and share the
file codec's 1 MiB and 100,000-cell bounds and exact scalar rules. In-memory byte
overflow and encoder cell overflow return `header` with size detail. Runtime
resource and cancellation diagnostics remain fatal.

```flux
<< "csv"

observation ::
    site  : s
    value : q
decoded : #observation^csverr := csv.decode "site,value\nfen,17/6\n"
```

Typed reads validate structure and header first, then convert cells in record and
schema field order. Input columns may be reordered. A header alone gives a valid
empty table, and raw reads leave header text as data. Empty optional cells are
absent and malformed nonblank cells fail. Wide integers and rationals remain exact,
and decimals keep scale. Writes use schema order and create new files.

| `csverr` alternative | Payload |
|---|---|
| `fileerr ioerr` | File or encoding failure |
| `header s` | Header or schema validation detail |
| `duplicate s`, `absent s` | Duplicate or required missing column name |
| `cellerr n s s` | Logical record number, field name, decoded text before conversion |
| `rowerr n` | Malformed logical record number |

Record numbers start at one, count the header when present, and ignore quoted line
breaks. [Typed CSV example](../examples/io/csv-typed.flx)

### Optionals and results

`?0` constructs absence in an Optional context, `?1 VALUE` constructs presence, `?+`
tests it, and `?!` unwraps or fails fatally. Map these scalar operations over
collections explicitly.

`^1 VALUE` and `^0 ERROR` construct a Result. The unused branch needs type context.
`^+` or `res.ok` tests success. Use `^:` to raise, `^0` to construct a failure
value, and `**` for numeric power. [Older power
spellings](#canonical-spelling-and-compatibility)

Checked types select Optional or Result for `@:` (map) and `@>>` (bind). Map keeps
the error type and failure provenance and leaves callback contexts nested.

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

Optional map, bind, and filter call the callback only on presence. Bind returns the
callback Optional directly. `opt.or_else` calls DEFERRED with unit only on absence.
`opt.fold` calls ABSENT with unit or PRESENT with the payload. Evaluate callback
expressions strictly in written order. Put delayed work in the callback body.
Returned actions stay suspended.

`opt.join` removes one layer. `opt.zip` pairs present payloads after evaluating both
operands. `opt.guard` maps true to present unit and false to absence. `opt.result`
evaluates ERROR strictly and uses it on absence. Result maps call only the selected
branch, and error mapping retains provenance. Result bind keeps the error type and
returns the original failure or the callback result. `res.partition` preserves
relative order on both sides, and `res.optional` discards failure provenance with
the error.

Apply calls the function once if both inputs are present or successful. A failed
Result function takes precedence over a failed argument. Traverse visits inputs left
to right until the first absence or failure. Collect takes already evaluated inputs
in order. Empty traversal and collection succeed with an empty sequence. Context
operations leave actions suspended.

### Actions and sequence composition

`@: F ACTION` constructs `act.map`. Each force runs ACTION and then calls F.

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

Construct actions with strict operands. On every force, `act.ap` runs the function
action, then the argument action, then calls the function. Bind runs its source and
then the returned action. Collect forces actions in order, and traverse calls and
forces one item at a time. The ordinary operations keep extra payload contexts
intact.

`seq.ap` enumerates Cartesian results with functions outermost. `seq.bind`
concatenates callback results left to right. Actions carried in sequences remain
values. [Context examples](../examples/tacit/contexts.flx)

Sequence collect chooses one item from each input sequence, the last sequence
varying fastest. `@// [[1z 2z] [3z 4z]]` yields `[[1 3] [1 4] [2 3] [2 4]]`. Keep
duplicates. Zero dimensions produce `[[]]`, and any empty dimension produces `[]`.
Evaluate the source before collecting.

Sequence traverse calls F once per item in order until the first empty choice or
fatal error. After all choices are nonempty, check combination count and row width
and admit their work and memory before expansion. An empty choice can yield an empty
product even when earlier choices alone would exceed the cardinality limit. Callback
and staging limits still apply.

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

Join removes one context layer. Result join keeps an outer error or returns the
inner outcome as is. Sequence join concatenates in order. Action join forces the
outer and then the returned action on each run.

Lift2 evaluates the callback expression and both contexts first. It maps the first
curried application over the left context, then applies the resulting functions to
the right. Left absence or failure skips the callback; on left success its first
stage runs before inspecting the right context. Left Result failure takes
precedence. Sequence lift2 runs all left stages before producing left-major
Cartesian results. Action lift2 defers both sides: on force, run the left action,
first callback stage, right action, and final stage. Extra callback contexts stay
nested.

`@::N F X1 … XN` generalizes this to 2–63 context operands plus F. Evaluate all
operands once from left to right. Map the first callback application, then apply
each remaining context in source order. Use one checked applicative context and
fixed parameters throughout. Sequence uses Cartesian application, Action stays
suspended, and Result preserves failure provenance.

#### Fallible and optional action composition

Ordinary action bind passes its whole payload. Ordinary traversal of
result-producing actions returns `![b^e]` and runs later actions after typed
failures. Use the following operations to short-circuit the inner context when
forced.

- `act.map_result F A` forces A and preserves an error or maps F over the successful value. F's return is a new success payload.
- `act.bind_result F A` forces A and preserves its error or passes its successful value to F and forces the action F returns. One error type applies across the chain.
- `act.traverse_result F XS` calls F and forces its action per item, in order, stopping at the first typed failure. Empty input gives successful `[]`.
- `act.ap_result AF AX` forces the function first, then the argument only on success, and calls the function if both succeed.
- `act.collect_result AS` forces already constructed actions in order until the first typed failure. Construction of the sequence remains strict.
- The corresponding `*_optional` operations stop on absence in the same order. Empty traversal and collection yield present `[]`. Map keeps additional contexts intact.

Traversal and collection check and reserve output capacity before callbacks or
forces. Typed errors retain provenance, and fatal diagnostics stop evaluation. Each
force runs the suspension again. [Fallible
pipelines](../examples/io/fallible-action-pipelines.flx) · [Optional
pipelines](../examples/io/optional-action-pipelines.flx)

#### Explicit composed-action types

`!<a^e>` and `!<?a>` denote `actres[e,a]` and `actopt[a]`. They select inner
short-circuiting behavior explicitly, while ordinary `!(a^e)` and `!(?a)` treat the
outcome as a payload. Prefix `!<` wraps an existing suspension and `!>` exposes it,
both without forcing. Use `! wrapped` in an action block to run a composed
suspension and get its Result or Optional, leaving nested payloads intact. Import
`actres` or `actopt` for the qualified operations:

| Boundary | Result action | Optional action |
|---|---|---|
| Wrap an existing suspension | `actres.wrap : !(a^e) -> actres[e,a]` | `actopt.wrap : !(?a) -> actopt[a]` |
| Expose the original suspension | `actres.unwrap : actres[e,a] -> !(a^e)` | `actopt.unwrap : actopt[a] -> !(?a)` |
| Lift a plain suspension | `actres.lift : !a -> actres[e,a]` | `actopt.lift : !a -> actopt[a]` |
| Suspend an existing outcome | `actres.from_result : (a^e) -> actres[e,a]` | `actopt.from_optional : ?a -> actopt[a]` |

`wrap` and `unwrap` share the suspension and its behavior when run. `lift` wraps a
plain action's value in success or presence when forced. The `from_*` operations
preserve the existing outcome and its provenance. `actres.recover` invokes its
handler on failure with the error payload and can change the error type.
`actopt.recover` invokes its handler with unit on absence. Both force the handler's
composed action in the same run. Fatal diagnostics are outside these recovery rules.

The checked types select composed `@1`, `@:`, `@::`, `@>>`, `@>.`, `@>/`, and `@//`
with the corresponding qualified operation's order. Both provide Functor,
Applicative, and Monad evidence. Result operations keep the first `actres` parameter
fixed except in explicit recovery. An absent Optional or failed Result source
contributes an unchanged structural value without invoking a callback. Failure or
absence from the composed effect itself short-circuits. Qualified `act.*_result` and
`act.*_optional` traversal takes sequences. [Composed
actions](../examples/io/composed-actions.flx) · [Ordered
traversal](#ordered-structural-traversal)

### Attached applicative lifting

Attach `@` to a lexically known callable. `f@` maps when f is unary, while `+@`,
`*@`, and other multi-input derivatives use ordered applicative lifting. The arity
stays fixed. Use the derivative directly, tacitly, or with `&`. Put a space before
`@` when it is a separate operator.

```flux
square => * . .
squares := square@ [2z 3z]
add_contexts : ?z -> ?z -> ?z => +@
total := add_contexts (?1 2z) (?1 3z)
```

The derivative follows `@:` or `@::N` for its arity. Sequence application is
Cartesian. Optional and Result retain absence and failure, and Action defers
execution. Callback contexts stay nested. [Counted
lifting](#derived-contextual-operations)

### Contextual comprehensions

Write `context[PROJECTION ; NAME : SOURCE, ...]` for contextual comprehensions. A
binding named `context` keeps its ordinary meaning. Begin with a generator and use
`NAME : SOURCE` for later generators or `NAME := EXPR` for pure bindings. A
qualifier sees earlier bindings, and the projection sees all of them.

Generators use checked `@>>` and the projection uses `@1`. A source or expected type
must fix the context, including fixed parameters such as a Result error type.

```flux
total := context[+ x y ; x: ?1 2z, y: ?1 (+ x 3z)]
```

This yields `?1 7`. Express rejection in the context itself. Guards and postfilters
are unavailable. Evaluate the first source before binding. Later qualifiers and the
projection run only when reached. Optional absence and Result failure skip
continuations, and Sequence preserves bind order. In Action, each force runs the
source and its continuations in order. Any inner Result remains payload data.

### Contextual calculus

Here `_M_` denotes one checked context. In a source signature use `~m[~a]` for an
abstract constructor and payload.

```text
pure : a -> _M_ a                               @1
map  : (a -> b) -> _M_ a -> _M_ b                 @:
apply: _M_ (a -> b) -> _M_ a -> _M_ b             @::
bind : (a -> _M_ b) -> _M_ a -> _M_ b             @>>
compose : (b -> _M_ c) -> (a -> _M_ b) -> (a -> _M_ c)  @>.
collect : T[_M_ a] -> _M_ T[a]                   @//
traverse : (a -> _M_ b) -> T[a] -> _M_ T[b]       @>/
```

`@1 X` evaluates X strictly and injects it into the expected context. For Optional,
Result, Action, and Sequence it selects `?1 X`, `^1 X`, `act.pure X`, or `[X]`,
respectively. Explicit composed actions also support injection. Annotate an
unconstrained call or reference with its result context. Result fixes the error type
and Action stays suspended.

```flux
optional : ?z := @1 5z
outcome : z^s := @1 5z
pending : !z := @1 5z
singleton : [z] := @1 5z
inject : z -> ?z := &@1
wrap : z -> ?z => @1 .
```

Apply and bind support the same contexts and keep a Result error type fixed. Map
keeps the callback's nested context, and bind uses the returned one. In a tacit body
`@>> G F` applies F to the input, then binds G. Map also supports collections.

#### Ordered structural traversal

The source structure T and target effect `_M_` are checked independently. Native
sources are Sequence, Optional, fixed-error Result, and concrete dense arrays under
the rules below. Nominal sources use a registered Traversable method. Effects
include Optional, Result, Sequence, Action, explicit composed actions, and sealed
nominal carriers. [Nominal effects](#nominal-ordered-traversal-effects)

- Visit the one payload of a present Optional or a successful structural Result. The source Result error type can differ from the effect's error type. A callback failure belongs to the effect.
- Inject an absent Optional or failed structural Result as a successful target value with the original structure and provenance. A Sequence effect gets one such alternative.
- For native structure and an Action effect, build a suspension. Traverse calls callbacks on force, once per reached item on each run. Collect takes already constructed actions and forces them only on execution. An empty structure calls no callback. Nominal source methods control when they construct callbacks.

```flux
choices(x: z): [z] := [x (+ x 10z)]
some : ?z := ?1 5z
none : ?z := ?0
present_choices := @>/ &choices some
empty_choice := @>/ &choices none
```

`present_choices` is `[?1 5 ?1 15]` and `empty_choice` is `[?0]`.

##### Shape-preserving dense traversal

Dense `@>/` and `@//` accept concrete Optional, Result, Action, ActRes, and ActOpt
effects. Success rebuilds the original shape with the new element type. Traverse in
logical row-major order, including strided views. Rank zero has one cell, and a zero
extent makes no calls. Each effect keeps its usual early-exit rules. Ordinary Action
carries a nested outcome as a value, while composed actions can short-circuit it.

```flux
half(x: z): ?q := ?1 (/ x 2z)
view := |: [|[1z 2z] [3z 4z]]
halves := @>/ half view
collected := @// [|[?1 7z ?1 8z] [?1 9z ?1 10z]]

!^ =>
    ! print (#. (?! halves), ,. (?! halves), ,. (?! collected))
```

The output is `([2 2], [1/2 3/2 1 2], [7 8 9 10])`. For Action, each force runs the
callbacks or collected actions again in logical order. Dense traversal uses a
concrete effect and keeps the ordinary shape and resource limits.

For Sequence as both source and effect, traversal and collection enumerate the
Cartesian product. Earlier inputs vary slowest. Zero inputs give one empty choice,
and the first empty branch stops traversal with no choices. Collection takes already
evaluated sequences. [Sequence composition](#actions-and-sequence-composition) ·
[Contextual choices](../examples/tacit/contextual-choices.flx) · [Branch
selection](#optionals-and-results)

#### Constructor-polymorphic contextual operations

Qualify a unary constructor in a complete signature. `functor ~m` supplies map,
`applicative ~m` adds injection and application, and `monad ~m` adds bind and
Kleisli composition. Traversable supplies Functor and Foldable independently of
Applicative.

| Constructor | Functor | Applicative | Monad | Foldable | Traversable |
| --- | --- | --- | --- | --- | --- |
| Optional (`?a`) | Yes | Yes | Yes | Yes | Yes |
| Result (`a^e`, fixed `e`) | Yes | Yes | Yes | Yes | Yes |
| Sequence (`[a]`) | Yes | Yes | Yes | Yes | Yes |
| Action (`!a`) | Yes | Yes | Yes | No | No |
| `actres[e,a]` (fixed `e`) | Yes | Yes | Yes | No | No |
| `actopt[a]` | Yes | Yes | Yes | No | No |
| Admitted source nominal | With an explicit declaration | With an explicit declaration | With an explicit declaration | With an explicit declaration | With an explicit declaration |

All uses of a constructor variable share its context and fixed arguments. `!(a^e)`
and `!(?a)` use Action evidence unless explicitly wrapped.

```flux
transform/2 : (~a -> ~b) -> ~m[~a] -> ~m[~b] | functor ~m => @:
inject/1 : ~a -> ~m[~a] | applicative ~m => @1
flatten/1 : ~m[~m[~a]] -> ~m[~a] | monad ~m => @>> .

chosen : ?z := inject 7z
double(x:z):z := * x 2z
both := transform &double [2z 3z]
```

At instantiation, the checker resolves concrete builtins or supplies evidence to the
lexical function for abstract operations. `@>/` and `@//` require `traversal ~m` on
an abstract effect. It implies Applicative and Functor and is a separate requirement
from Monad or Applicative. Native effects use dedicated ordered kernels. An owning
module can register a sealed adapter. On older code that used `applicative` for
ordered collection or traversal, use `traversal`.

A complete signature ending in `| _` infers the required capabilities of its
quantified constructor variables. Ordinary class constraints remain explicit. The
checked interface publishes source and effect requirements separately. A method on a
kinded owner can infer fixed-head requirements in the same way.

```flux
>> walk
walk/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | _ => @>/

next(x: z): ?z := ?1 (+ x 1z)
walked : ?[z] := walk &next [4z 7z]
```

`walk` exports `traversable ~t` for the source and `traversal ~m` for the effect.
This call checks them as Sequence and Optional.

#### Nominal contextual instance declarations

Use one owner-scoped `instance` declaration to register symbolic methods, or use
separate capability declarations. Both use the same lexical ownership, signature,
dependency, and HIR checks.

```text
instance box ::
    @:  := map_box
    @1  := box_pure
    @:: := box_apply
    @>> := box_bind
```

Name local direct callables for roles. `/:` registers fold and `@>/` registers
traversal of the source. Supply `@1` and `@::` together. An attached index, as in
`instance reader[2] ::`, selects the varying payload parameter. The other parameters
stay fixed.

The declaring module can register one map method at module scope. Importing the type
exposes the instance, and aliases share the same identity. The method may stay
private.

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

Map needs a local arity-two callable with complete signature `(~a -> ~b) -> T[~a] ->
T[~b]` and distinct, separately quantified payloads. First-order owners use an
unqualified signature. Kinded owners may constrain fixed heads. Dependencies can
include root callables, constructors, and checked contextual evidence. Admission
follows all reachable checked targets, including abstract dispatch and nested
closures or suspensions, and rejects reads of eager root values. Install admitted
callables before value initialization with their bodies suspended until called. The
method supplies direct map, `&@:`, and generic Functor evidence.

With Functor, register Applicative by supplying exactly `pure` and `apply`. Their
complete types are `~a -> T[~a]` and `T[~a -> ~b] -> T[~a] -> T[~b]` using one
nominal owner and distinct unconstrained payloads. They provide `@1` and `@::` in
direct, first-class, and generic code. Injection still needs an expected
constructor.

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

With Applicative, register Monad using one local `bind` with signature `(~a ->
T[~b]) -> T[~a] -> T[~b]` and distinct quantified payloads. A first-order owner uses
an unqualified signature. This supplies direct and first-class `@>>`, Kleisli
composition `@>.`, and generic Monad evidence.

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

Use a one-based payload slot for a multi-parameter owner. A unary owner defaults to
slot one. All other parameters must be independently quantified and identical in
every occurrence, including callback results. Preserve the slot across uses,
aliases, and registrations. An explicit Applicative or Monad slot must agree with
the owner's Functor slot.

A unary constructor parameter declared as `~m/1` can be fixed, while the varying
payload must be an ordinary type parameter. Constrain a fixed head on the method's
complete signature, for example `functor ~m` or `monad ~m`, or infer its obligations
with `| _`. A method may require stronger capabilities than it provides.
Requirements refer to fixed unary constructor variables of the owner. A Traversable
method uses a separate quantified head for its `traversal` effect.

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

A concrete operation or first-class reference requires its selected method's
evidence. For example, `@1` checks the requirements of `pure`. Abstract Applicative
requires both methods and Functor. Abstract Monad also requires bind. Resolve
evidence by checked constructor identity. A nominal Applicative or Monad needs a
separate registration to serve as an ordered traversal effect. [Nominal traversal
effects](#nominal-ordered-traversal-effects)

```flux
tagged[~key, ~value] ::
    | tagged_value ~key ~value

functor tagged[2] ::
    map := &tagged_map

tagged_map(f: ~a -> ~b, x: tagged[~key, ~a]): tagged[~key, ~b] := ?= x =>
    tagged_value key v : tagged_value key (@ f v)
```

#### Constructor-polymorphic folds and traversal

`foldable ~t` supplies a finite ordered source for `/:`. `traversable ~t` supplies
traversal plus Foldable and Functor. Optional, fixed-error Result, and Sequence
supply these structural witnesses. Action contexts do not. The source and effect
error types can differ. Require `traversal ~m` separately for the effect, even when
both roles use the same variable.

```flux
walk/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | traversable ~t, traversal ~m := &@>/
fold/3 : (~b -> ~a -> ~b) -> ~b -> ~t[~a] -> ~b | foldable ~t := &/:
options(x:z):[z] := [x (+ x 1z)]
from_optional : [?z] := walk &options (?1 4z)
total := fold &+ 0z [1z 2z 3z]
```

Once checking resolves lexical evidence, these calls use the corresponding ordered
kernels.

#### Nominal ordered traversal effects

An owning module can register an admitted Applicative as a traversal effect when its
unary nominal record has one field `value : ?~a` or `value : !~a`. Write `traversal
OWNER ::` with one indented `value` entry naming the carrier. This supplies the
effect role of traversal.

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

This prints `?1 [2 4]` and `?0` because the first absence stops the second traversal
before division by zero. For an Action carrier, use `!~a` for the field and `wrap`
parameter and define the three methods on Action. Force the result with `! (.value
pending)`.

Admission checks the owner identity, carrier, and method signatures. Aliases share
the same registration. The Optional kernel calls in order until absence. The Action
kernel delays callbacks and forces until execution of its `value` suspension. A
nominal source method can choose its own timing or delegate to the native kernel.
Registration checks types and ownership rather than algebraic laws.

Collection receives existing contexts in strict operand order. Both operations wrap
the result in the same nominal owner and use ordinary diagnostic, cancellation,
work, and failure rules.

#### Nominal structural instances

Register a local root method with `foldable T ::` and `fold := &fold_T`. Its
signature is `(~b -> ~a -> ~b) -> ~b -> T[~a] -> ~b` with independently quantified
payloads and no payload constraints. This supplies direct and first-class `/:` and
generic Foldable evidence. For a multi-parameter type, designate the payload slot,
as in `foldable T[2] ::`. Any Functor registration must use the same slot. Preserve
fixed arguments.

With Functor and Foldable, register one `traversable T ::` with `traverse :=
&traverse_T`. Its complete type is `(~a -> ~m[~b]) -> T[~a] -> ~m[T[~b]] | traversal
~m`, with distinct payload and effect variables. This supplies the source of `@>/`
and `@//`, which traverses with a typed identity callback.

Admission checks signatures and dependencies. A source method defines callback order
and timing, and can delegate to the built-in ordered kernel to retain its deferral
and early-exit rules. The tree example gathers finite leaves left to right,
traverses them using the sequence kernel, and restores the original shape on
success. It stops on typed failure, absence, empty choice, or fatal error according
to the effect. Action forces callbacks only when run, and ordinary Action retains
nested Results as data. [Tree traversal](../examples/modules/traversal/demo.flx)

The following equations use function-first bind:

```text
bind(f, pure(x)) = f(x)
bind(pure, m) = m
bind(g, bind(f, m)) = bind(x -> bind(g, f(x)), m)
map(f, m) = bind(x -> pure(f(x)), m)
```

Compare the outcomes, including typed errors, of finite computations that run within
limits. For Action, compare forced results and ordered effects from equivalent host
state. Preserve strict operand order, construction timing, and failure boundaries
when rewriting. For example, `act.pure (F X)` evaluates the call immediately. An
action block defers it. [Observation contract](observational-equivalence.md)

### Text, regular expressions and dates

`str.upper`, `str.lower`, and `str.trim` take and return text using Unicode rules.
`str.split DELIMITER TEXT` keeps empty fields, including endpoint empties with an
empty delimiter. `str.join DELIMITER PARTS` inserts a delimiter between parts.

`str.graphemes TEXT` returns Unicode 17 extended grapheme clusters in input order
and preserves their source bytes. `str.grapheme_count TEXT` counts them without
building the sequence. Empty input yields `[]` or `0n`. Core operators `#`, `[:`,
`:]`, `sect`, and `rev` use Unicode scalars.

`str.nfc` and `str.nfd` normalize by canonical equivalence, and `str.nfkc` and
`str.nfkd` also apply compatibility mappings. NFC and NFKC compose the normalized
result. These operations return text using Unicode 17. Literals, equality, and
grapheme operations preserve the original normalization. Text utilities admit up to
8 MiB of input and meter UTF-8 work. Normalization also caps output at 8 MiB and
reserves combining scratch. Grapheme splitting checks collection and storage limits.
Limit diagnostics are fatal.

`rx.find PATTERN TEXT : (?s)^rxerr` returns the leftmost whole match or absence.
Invalid or too-complex patterns give `badpattern s` carrying the pattern. Unicode
regexes omit backreferences and lookaround. Limits are 64 KiB of pattern and 8 MiB
of search text.

`dt.days DATE : z^dterr` and `dt.date DAYS : s^dterr` convert between proleptic
Gregorian `YYYY-MM-DD` in 0001–9999 and days since 1970-01-01. Invalid values give
`baddate s`.

### Typed JSON

Pure `json.encode VALUE : s^jsonerr` and `json.decode TEXT : a^jsonerr` use checked
types. Decode requires a concrete target made of `n`, `z`, `q`, `d`, `b`, `s`, `c`,
unit, optionals, sequences, tuples, or closed records. Generic records can use
nested applications and regular recursion. If recursive expansion changes type
arguments, it must descend into an existing argument. Null represents unit or
absence by target type. Reject ambiguous null targets, such as `?()` or conflated
nested optionals, and present-null payloads on encode.

Numeric decoding preserves wide integers and decimal scale. Encode rationals with
finite decimal expansions. Reconstruct fields in schema order and reject duplicate,
missing, or unknown keys. Malformed text gives `invalidjson s`. Invalid shapes,
unsupported representations, and codec limits give `jsonshape s`. Tracked memory
exhaustion is fatal. The codec limits input and output to 1 MiB and bounds nesting,
node count, and numeric expansion, including a 1,000,000-digit decode budget. [Typed
JSON example](../examples/library/json.flx)

## Tail execution

A saturated user call in a supported tail position uses checked callable
evidence without keeping an ordinary pending return frame. Tail positions
include a block's last expression, a chosen case or match arm, and the final
pipeline stage. Operands, result wrapping, and effects keep their order and
boundaries. Tail transitions still consume work, and non-tail nesting and deep
values remain bounded. [Tail execution example](../examples/tacit/tail-execution.flx) ·
[Runtime policy](implementation.md#runtime-policy)

## Native environment

Use `flux` or `flux repl` for the interpreter. It keeps accepted declarations
between submissions and uses the same checker and evaluator as scripts. `flux
--help` shows options, and `flux --version` prints the language draft and
implementation version.

| CLI command | Purpose |
| --- | --- |
| `flux`, `flux repl` | Open the interactive interpreter without script arguments |
| `flux FILE [-- ARGS...]` | Run a checked script. `flux run-hir FILE [-- ARGS...]` is an alias that follows backend selection. |
| `flux check FILE`, `flux hir FILE`, `flux interface FILE` | Check, inspect HIR, or list exports without running the script |
| `flux fmt FILE`, `flux fmt --check FILE` | Print formatted source or verify formatting |
| `flux doc [NAME]` | List operations or explain a name. Quote symbols in the shell, as in `flux doc '@:'`. |
| `flux plan FILE` | Inspect numerical plans without running the script |
| `flux phases FILE`, `flux profile FILE [-- ARGS...]` | [Time or profile execution](implementation.md#script-resource-profiling) |

The default backend is HIR. Use a leading `--backend hir` to request it or
`--backend vm` to require verified VM execution. `FLUX_BACKEND` sets the policy when
the flag is absent. Strict VM fails when verified ownership is incomplete. [Backend
selection](implementation.md#registrum-scalar-execution-experimental)

For older source, use `migrate` on the pinned converter and check its output with
the current CLI. [Migration](migration.md)

| REPL commands | Purpose |
| --- | --- |
| `:help [NAME]`, `:doc NAME`, `:sig NAME` | Discover commands, native operations and checked declarations |
| `:type EXPR`, `:schema EXPR` | Inspect a static type or table schema |
| `:scope`, `:modules` | Inspect admitted bindings and imports |
| `:load PATH`, `:reset`, `:quit` | Admit declarations, reset the environment, or leave |
| `:view EXPR`, `:time EXPR` | Evaluate once for bounded display or timing |
| `:history`, `:replay N` | List accepted expressions or explicitly run one again |
| `:set`, `:set KEY VALUE` | Inspect or change presentation settings |

Discovery, static queries, and loads check without executing initializers,
callbacks, or actions. A failed declaration or load preserves the accepted session.
Replay can repeat effects, and reset cannot undo them. Use bare `:q` to exit and `:q
5` to convert a value.

The terminal editor highlights syntax and offers Tab completion, indentation, and
in-memory history. Enter continues incomplete input with indentation. Submit an
indented block with a blank line. Ctrl-C cancels pending input and Ctrl-D exits. Set
`NO_COLOR` (even empty) or `TERM=dumb` to disable syntax colors. Piped input or
redirected output uses a plain reader without a banner, prompts, or highlighting.
For a script named `repl`, use `flux ./repl`.

For example, enter these commands at the REPL:

```text
:doc lin.solve
:type / 17 6
:set ascii on
:view form [2n 2n] [1z 2z 3z 4z]
:time +/ [1z 2z 3z]
```

Structured previews keep exact values and logical array or row order. Limits include
20 table rows, 12 columns, 32 sequence items, 100 dense cells, 32 characters per
cell, depth 8, and 64 KiB of output. Use `:set rows`, `cols`, `ascii`, and `display`
to adjust presentation. Display modes are `auto`, `plain`, and `structured`.
Precision applies only to approximate display, with 1–17 significant digits or
`auto`. Explicit `:view` is always bounded. Plain previews use ASCII, and auto mode
keeps the plain transcript on piped input. Previews mark truncation and escape
control characters.

Document declarations with consecutive standalone `---` comments immediately before
them. Help follows checked names, including imported exports, and displays comment
examples as text. Lines inside block comments are ordinary comment content.

## Proposed and unimplemented

Static shape-indexed types, a package registry, and native compilation are
unavailable. External streaming is limited to supported IPC folds, and deferred
queries require in-memory tables. [Deferred
queries](#deferred-queries-and-table-analytics) · [IPC
folding](#arrow-ipc-and-parquet)
