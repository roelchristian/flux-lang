# Flux language reference

Normative language and library rules, with reference implementation limits
identified separately. See [examples](../examples/README.md),
[Rust implementation](implementation.md) and [changes](../CHANGELOG.md).
Code blocks marked `flux` are complete files that check under the default
syntax. The labeled grammar, schematic fragments and REPL input are not
standalone source files.

## Source, grammar and layout

Source is ASCII. Identifiers match `[a-z][a-z0-9_]*`; `_` is a wildcard.
Qualified names (`csv.read`) and selectors (`.reading`, `.1`) have distinct
tokens. Longest applicable token wins: `-2z` is a literal, `- 2z 1z` a call.
Strings use double quotes and characters single quotes. Escapes include
`\n`, `\t` and `\u{HEX}` (a Unicode scalar); unescaped controls are forbidden.
Booleans are `0b` and `1b`. Outside literals, `--` starts a line comment;
standalone `---` is a documentation convention. Comments do not affect execution.

### Canonical declaration forms

Prefer a direct tacit declaration for a function that reads as a prefix
expression. Use named parameters when a name clarifies the computation.
Neither form infers a direct arity from the type or the body.

| Form | Contract |
| --- | --- |
| `x := EXPR` | Bind an immutable value. A function value is invoked with `@` or `@@`, not direct prefix application to the binding. |
| `f => BODY`, `f/N => BODY` | Declare a direct callable. An explicit N fixes the input count; otherwise lexical evidence determines it (unary by default). |
| `f(x, y) := EXPR` | Declare a direct callable. The parameter list determines its arity. |
| `t :: SCHEMA` | Declare a nominal record or sum type, optionally with type parameters. |
| `f/N := FUNCTION` | Declare a direct callable backed by a tacit function, reference or lambda. Useful when N is smaller than the function's full curried arity. |

The following grammar describes declaration heads. Quoted punctuation
denotes source tokens; unquoted brackets enclose optional syntax and
unquoted braces denote repetition.
An indented body and its item boundaries follow the [layout rules](#restricted-offside-syntax).
See [types](#types-and-inference) for annotations and qualifiers.

```text
declaration     = value | named | tacit | nominal | callable-value ;
value           = name [ ":" TYPE ] ":=" expression ;
named           = name "(" parameters ")" [ ":" TYPE ] [ qualifiers ] ":=" expression ;
tacit           = name [ "/" arity ] [ ":" TYPE ] [ qualifiers ] "=>" tacit-body ;
nominal         = name [ "[" type-parameters "]" ] "::" schema ;
callable-value  = arity-head ":=" function-form ;
arity-head      = name "/" arity [ ":" TYPE ] [ qualifiers ] ;
parameters      = parameter { "," parameter } ;
parameter       = name [ ":" TYPE ] ;
```

A file contains imports, exports and declarations, with an optional
anonymous action as its last item. Libraries have no entry, and `main`
is not special. Type and value namespaces are distinct. Named parameters
may share types (`add(x, y: z): z`) or all omit them. A declared result
requires types on all named parameters; qualifiers require a complete
callable signature. In an arity head the name, slash and unsuffixed arity
numeral are adjacent; N is 1–64. Modules publish the lexical arity
separately from the type. Value and callable headers are not interchangeable
even if their inferred function types are equal.

Use four spaces per level, vertical operands for long expressions and aligned
guards and fields. `flux fmt FILE` prints one file without editing it or its
imports. `flux fmt --check FILE` is quiet on success and reports noncanonical
or invalid input. Formatting is idempotent; it preserves tokens, parentheses,
literals and comment wording while adjusting whitespace.

### Ordo canonical syntax

Use newlines between computational items and commas between fields or
entries in compact data. Array dimensions follow `|`, as in
`array[z | 2 4]`; rank zero is `array[z |]`. The semicolon is reserved
and has no operator meaning. It remains ordinary text inside literals and
comments.

Canonical syntax is the default for the CLI, formatter, REPL and imported
source. Use indented computational scopes, not authored computational braces
or the historical inline `=> (...)` scope. Braces still delimit data and type
forms. To admit an unmigrated file graph, put `--historical-syntax` before the
command. Both policies share the same checked parser and runtime; Rust
embeddings opt into canonical parsing with `parser::SyntaxPolicy::Canonical`.

Canonical mode also retires builtin uses of `^`, `^/`, `&:`, `take`,
`drop`, `slice`, `flat`, and `tr` (see the [migration table](#canonical-spelling-and-compatibility)).
Only genuine builtin bindings are affected: user declarations can still
use those names, qualified library members such as `stream.take` keep their
identity, and type and failure uses of `^` are unchanged. Replace the old
tacit hook `@?` with an explicit identity branch. The explicit fork `@*`
remains available for a computed combiner.

### Restricted offside syntax

An offside block uses a line-ending `=>` and a more-indented body rather than
explicit braces. The first nonblank, noncomment body line establishes the
block's margin. Another line at that margin starts a new item; deeper lines
can continue a prefix expression or open a nested body. A dedent closes
the block and returns to an enclosing margin. Use spaces, not tabs, for
indentation. Blank lines and comments do not start items, and an arrow inside
a literal or comment is only text. Explicit delimiters protect their contents
from the enclosing offside margin.
The explicit grammar still decides call arity, where a value is required and
which forms may execute effects. The reserved `=>` is not the comparison
tokens `= >`; put a space between those tokens.

| Offside opener | Body |
| --- | --- |
| `=>` | Pure computation ending in a value |
| `? =>`, `?= EXPR =>`, `^= EXPR =>` | Guard, match and recovery arms |
| `\| =>` | Pipeline stages |
| `! =>`, `^ =>`, `!^ =>` | Suspended action, typed failure scope and suspended fallible action |
| `& =>`, `&N: =>` | First-class tacit function |
| `@ =>`, `@. =>`, `@, =>` | Generalized fork, composition and pairing in a tacit body |
| `. =>`, `record =>` | Structural or nominal record fields |

An indented multiline declaration body after `:=` can contain local
declarations followed by its value. A deeper continuation of one prefix
expression needs no block. A dedent before all operands have been supplied
is an error. After `::`, indent fields or sum variants to omit the type's
braces. Group a match or recovery subject that itself begins with `=>`
so its body is distinct from the arms. Newlines at an offside margin and
between top-level declarations establish grammatical item boundaries.
A nested arrow body can establish its own margin in a tuple, sequence or
table literal; its siblings do not fill an unfinished prefix application.

```flux
sq/1 : z -> z => * . .

total := | =>
    .. 1z 5z
    @: &sq $
    +/ $

!^ =>
    ! print total
```

This prints `55`. In `!^ =>`, a line starting with a bare execution
`!` is a statement, even at the end; its unit success is discarded and
failure propagates. Use a grouped expression such as `(! action)` for a
final value instead. In an ordinary `! =>` block the final expression
retains its usual value. Modules handle layout independently and report
errors at the authored location, including in imports. The formatter
preserves meaningful margins and comments. It does not migrate old syntax.

### Concordia source migration

Use `flux migrate --to 0.40 FILE` to print a migration candidate without
modifying files or executing actions. It replaces resolved builtin occurrences
of `^`, `^/`, `&:`, `take`, `drop`, `slice`, `flat` and `tr` with
`**`, `math.sqrt`, `*.`, `[:`, `:]`, `sect`, `,.` and `|:`, respectively.
Type and error uses of the caret, names bound by the program, literal contents
and comments are untouched. The root file is the only file transformed;
relative imports are loaded to resolve lexical identity and callable arity.
Square root uses the root's existing native math alias or adds a fresh one.
The command refuses a rewrite if its replacement binds to a different
callable or the added import could change a native error constructor.

Write compounds as a single token and separate adjacent independent operators
with spaces: `@ &square x`, `@ .method row x`, `* .field .`, and `| :q x`.
The canonical scanner matches registered compounds longest-first; the
compatibility scanner recognizes earlier compact boundaries. Migration and
formatting insert a space when needed to carry those original tokens over to
canonical scanning. Selector, type-variable, numeric-sign and reification
adjacency such as `.field`, `~a`, `-2` and `&square` remains meaningful.

Compatibility spellings remain accepted in historical mode. Prefer direct
prefix syntax over redundant tacit `@*`, and an explicit identity branch instead of `@?`.
The migrator reports legacy forks and hooks for review rather than changing
which function value is called, capture timing, or evaluation order. Use
`@ =>` for a generalized fork when the combiner is a computed function.
First-class composition `@.` is not deprecated.

### Ordo source migration

Use `flux migrate --to 0.41 FILE` to print a canonical candidate. The
command checks the historical module graph without evaluating it, rewrites
authored separator and scope spans, applies Concordia's unambiguous
spelling changes, and checks the candidate with the canonical grammar.
It compares typed HIR, ignoring source locations but retaining types,
operation evidence, ordering and shape guards. Neither the input nor any
imported file is overwritten. Migrate imported modules first, save the
candidate at its original module location after review, then format and check it with
`flux fmt FILE` and `flux check FILE`.

The tool preserves literal contents and comment wording. Cases without a
proven automatic rewrite are refused rather than emitted: in particular,
legacy anonymous tacit bodies with different operand grammars, the inline
computational `=> (...)` form, and ambiguous legacy hooks. Spell ordinary
identity followed by a separate pure block as `(.) =>`, not `. =>`; group a
reified identity as `(&.) =>` when needed in the historical policy. If
`^/` needs a new math import, first run the 0.40 migration and review
the import before migrating the result to 0.41.

## Expressions and evaluation

Calls are strictly prefix. Parentheses group an expression; `()` is unit,
`(a, b)` a tuple of at least two elements, and `[a b]` an ordered sequence
without commas. `:=` binds immutably. Operands evaluate left to right,
including strict Boolean `&&` and `||`. Control forms are exceptions:

- `? CONDITION YES NO` evaluates only the selected branch.
- `? =>` introduces ordered guard lines of the form `CONDITION : VALUE`.
  Only the selected value is evaluated. A final `_ : DEFAULT` is required.
- `?? FALLBACK OPTIONAL` evaluates OPTIONAL first and FALLBACK only on absence.

A pure block ends with an expression. An indented `| =>` pipeline evaluates
its source once, then at least one stage. In stages, each `$` denotes the
preceding value; it is not bound in the source. The last stage supplies the
result. See
[pipelines](../examples/basics/pipeline.flx).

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
body's lexical input evidence. It can be inferred from the highest
positional index, the number of argument holes, the arity of a complete
bare callable body, or a modifier with a fixed invocation arity. Bare `.`
requires one input. Without evidence the default is one. An explicit
annotation describes the resulting type; it never supplies direct arity.

In `name/N => BODY`, N is both the
direct call's operand count and the tacit body's input count, from 1 to
64. For example, write `sq : ~a -> ~a | num ~a => * . .` with a complete
annotation. When written, the slash, name and unsuffixed numeral are
adjacent. Prefer inferred arity when the body supplies sufficient
lexical evidence. Keep explicit arity when ignoring inputs, as in
`first/2 => $1` and `constant/3 => 42z`, or when returning a residual
function, as in `difference/1 => -`. Interfaces
publish the resolved count independently of type. Forward bare aliases
are resolved lexically before parsing operands; a bare-alias cycle needs
an explicit `/N` on a member. Inconsistent evidence is rejected instead
of selecting an interpretation by type. Historical mode still treats
an omitted arity as one: preserve the prior residual function meaning
of a declaration such as `difference => -` by writing
`difference/1 => -` when migrating. To preserve that behavior
mechanically in canonical pre-Numerus source, use
`flux migrate --to 0.46 FILE` to print a checked candidate with explicit
unary arities. Migrate dependencies first. A line-ending
`Name =>` followed by field assignments in expression position still
constructs a nominal record only if Name resolves to its constructor. A body can follow `=>` on the same line or start
on the next line at a deeper margin. Direct operands evaluate once, left
to right, before the body is constructed. Partial application does not
evaluate the body's captures early. See [direct calls](../examples/tacit/callable.flx)
and [an imported callable](../examples/modules/callables/demo.flx).

### Inputs, constants and captures

Inside a unary tacit expression, `.` supplies its input. In an ordinary
expression, `.` is the first-class polymorphic identity; `&.` remains
compatible. `.field` and `.1` are unchanged. In a tacit body, `$1` through
`$N` select its arguments; the numeral must be adjacent and unsuffixed.
Bare `$` still belongs to a pipeline. In canonical tacit bodies,
each `_` binds a different input in written order: `* _ _` multiplies
two inputs, whereas `* . .` squares one. For duplicate or reordered
inputs, use indexed projections. A tacit input scope cannot mix holes
with either `.` or indexed projections. Grouping and indentation
do not reset hole numbering within a body. Nested anonymous functions
and callback slots start independent input scopes; computed captures
are ordinary expressions and do not contribute input evidence. Outside a tacit body, the meanings
of `_` in patterns and types are unchanged. A tuple is one argument,
not an implicit list of arguments to spread.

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

Lexical declarations, imports, builtins, constructors and selectors
supply head arities before type inference. A function-valued binding
does not gain a syntactic arity from its type. Use a general fork when
the combiner's syntactic arity is not known. In this schematic fork,
`COMBINER` and `BRANCH` are placeholders:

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

This rule also applies to the corresponding qualified native operations,
for example `opt.map sq`, `stream.filter (> . 0z)` and `arr.fold 1n + 0z`.
Import aliases do not change operand roles. These operations use their
registered callback position and arity; source-module functions still
treat ordinary operands as branches. Use `@=` to capture a computed
function at construction time. For example, a qualified fold retains the
one-based axis convention and its callback position:

```flux
<< "arr"
axis_total : array[z] -> array[z] => arr.fold 1n + 0z
```

Operations that allow an implicit unary source take a written source
branch when the body has more than one input. They retain the ordinary operators'
types, ordering and failure rules; none implicitly executes actions
or unwraps optionals or results.

### Anonymous tacit arity

Write `&(BODY)` for a compact first-class tacit function with inferred
arity, or `&N:(BODY)` for an explicit count from 1 to 64. The prefix
punctuation is adjacent. For example, `&(* . .)` squares its input, and
`&(- $2 $1)` subtracts the first argument from the second.
The parentheses delimit a single modern tacit expression: they do not
denote an ordinary tuple or an additional call. A compact function may
itself be an operand, for example `@: &(* . .) xs`. Compact and layout
bodies use the same lexical references, capture timing and generalization
rules.

A contextual operation can construct a reusable function without another
modifier: omit the unary source in `&(@: sq)`, `&(?: (> . 0z))`,
`&(@[] 3n +/)`, `&(@[ +/)`, `&(@] +/)`, `&(@][ 3n +/)` or
`&(/: + 0z)`. In a registered callback slot, a
previously bound function is itself the callback, whether the surrounding
body is named, compact or laid out. In an inferred unary anonymous body,
a captured local callback still defers reading its binding until it is
invoked, so an empty input does not read an uninitialized local.
A configuration value is not an
implicit constant: capture it explicitly with `@=`:

```flux
width := 3n
rolling := &(@[] (@= width) +/)
```

Use the same capture when an ordinary expression computes the callback
at construction. The width and callback captures run in written order,
before any invocation; supplying a callback does not execute it.

`& =>` uses the same lexical inference rules for a layout body;
`&N: =>` fixes the number of inputs. Neither declares a directly callable
name. Braced anonymous functions and forks belong to the historical
policy. Use a nested explicit-arity tacit function as a combiner when
operands need independent input arities.
See [multiple inputs](../examples/tacit/nary.flx) and
[partial application](../examples/tacit/partial.flx).

### Combinators outside tacit blocks

`@. G H`, `@, F G`, and `@& F G` take two ordinary function values
and return a first-class unary function. They are referenceable as
`&@.`, `&@,`, and `&@&`. Construction evaluates operands once, left to
right, without invoking them. Invocation follows the composition,
pairing and product order above. In compatibility source, `@.field` and
`@.1` split as application followed by a selector. For a callable field,
write `@ .field ROW X` to call the selected value. To apply the selector
itself, write `@ &.field ROW`. Use `@& &f &g` for product mapping and
`@ &f X` for application to a function reference.
See [the combinator example](../examples/tacit/combinators.flx).

### Operatoria: function modifiers

Modifiers are ordinary first-class, curried functions. Constructing a
modifier's result evaluates its written operands left to right, once.
It does not invoke the supplied callback. Apply or compose the modified
function using the usual `@`, `@@` and `@.` operators, or pass it as a
callback. The corresponding references (for example, `&@~`) allow the
modifiers themselves to be passed around and partially applied.

| Construction | Invocation |
| --- | --- |
| `@~ F` | Swap two curried arguments: supplying X then Y calls F on Y then X. |
| `@** N F` | Apply F successively N times to one input. F preserves the input type; N is a natural. Zero steps return the original input. Iterations and callback work are metered. |
| `@# K F` | Apply F to rank-K cells of an array, as in `arr.rank K F ARRAY`. |
| `@*: F` | Apply the binary F to the Cartesian pairs of two dense arrays, as in `arr.outer F A B`. |
| `@>[] W F` | Construct a unary sequence function; on input XS, apply `@[] W F XS`. |

In a modern tacit body these forms designate the same modifiers, using
the enclosing input(s) when a modified function is the body or a branch.
Write `back/2 => @~ -`, `offset/1 => @** 3n inc` or
`row_totals/1 => @# 1n row_total`. Callback operands denote functions,
not all-input tacit branches. A tacit count or rank is a literal or an
explicit `@=` capture. A callback failure stops iteration at that
step; actions returned as values remain suspended. Use the ordinary
modifier form when constructing a function with a computed count. The
same tacit literal-or-capture rule applies to the width in `@>[]`.
Prefer `rollsum => @[] 3n +/` for a direct declaration, or
`rollsum := &(@[] 3n +/)` for a reusable function value. Existing
`@>[] W F` and its curried reference `&@>[]` remain available with
their original operand and construction rules.

`@:: MF MX` is contextual application, `@>> F MX` is bind, and
`@>/ F XS` traverses a sequence with a contextual callback.
Application and bind admit optionals, results, suspended actions and
sequences; traversal admits optional, result and action callbacks.
These spellings select their existing qualified operation before HIR
execution. Composition laws and evaluation boundaries are described under
[contextual calculus](#contextual-calculus). A concrete contextual input,
callback or result annotation must determine the operation. References such as `&@::` also need a
checked context; there is no runtime overload search. Result error
types and action suspension, Cartesian sequence ordering and failure
rules remain those of the [contextual operations](#actions-and-sequence-composition).
In a unary tacit body the source branch can be omitted, for example
`collect/1 : [z] -> ?[z] => @>/ next`. The old standalone `@>` remains
retired. See [the modifier example](../examples/tacit/modifiers.flx).

### Compositio

`@>. G F` constructs a function equivalent to applying bind as
`@>> G (@ F X)` when called with `X`. The expressions supplying G and F
are evaluated exactly once, in written order (G, then F); neither
callable is invoked until the resulting function receives its input.
An optional absence or result failure skips G; a Result uses a common
error type. Action composition suspends both effects, runs F's action
before G's action on each explicit force, and treats an inner Result
as a payload, not an automatic short circuit. Sequence composition
concatenates G's returned sequences in F's output order.

In a tacit body, `@>. G F` uses the same bind contract: G is a unary
continuation, and F is a branch receiving the original tacit input
bundle. Ordinary `&@>.` needs a checked context from its type annotation
or supplied functions. The schematic `_M_` used in help denotes a
concrete supported context, not a source-language type constructor.

`@// XS` and references `&@//` select `opt.collect`, `res.collect` or
`act.collect` from the checked item type or an expected contextual
result. An empty sequence with no contextual evidence is ambiguous.
The input sequence is already evaluated before collection: optional and
result collection return the first absence/failure, while action collection
constructs an action that executes every item from left to right on each
force, without unwrapping Results produced by the actions. There is no
sequence-context collect overload. These compounds are spellings in
canonical syntax; the historical scanner keeps the former punctuation
boundaries.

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
or context; user-defined functions do not lift implicitly.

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

Prefix type constructors bind before `^`, which binds before `->`.
`?q^e` means `(?q)^e`; `!q^e` wraps an action, whereas `!(q^e)` is an
action returning a result. `[q^e]` is a sequence of results. Parenthesize
nested results; bare carets cannot chain.

### Schemes, constraints and recursion

A named variable is adjacent `~name`; repeated names within a signature
share a variable. A row tail gives it row kind. Use `_` for inference.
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
instance search, declaration-order priority, higher-kinded parameter,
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
| `@` | Function application, transformation and contextual composition | `@`, `@@`, `@:`, `@.`, `@,`, `@&`, `@=` |
| `&` | Callable reification or construction of a function value | `&f`, `&+`, `&.field`, `&(BODY)`, `& =>`, `&N: =>` |
| `.` | Identity, projection and access | `.`, `.field`, `.1`, `.:` |
| `+` | Addition and combination | `+`, `+/`, `+:` |
| `-` | Subtraction and arithmetic negation | `-`, `-:` |
| `*` | Multiplication, products and contraction | `*`, `**`, `*.`, `*:`, `*=`, `*/.`, `*/:`, `*/#` |
| `/` | Division or collection contraction | `/`, `//`, `+/`, `@/`, `/:` |
| `\` | Scan and explicit abstraction | `\:`, `\ x -> EXPR` |
| `?` | Choice, absence and selection | `?`, `?=`, `?:`, `??`, `?1` |
| `^` | Typed failure, results and recovery | `^0`, `^1`, `^?`, `^=`, `^:` |
| `!` | Suspension and explicit execution of effects | `!`, `! =>`, `!^ =>` |
| `#` | Cardinality, shape and tables | `#`, `#.`, `#*`, `#:`, `:#`, `#[` |
| `~` | Boolean negation and attached type variables | `~`, `~a` |
| `:` | Types, definition and conversion | `:`, `::`, `:=`, `:q` |
| `=` | Equality and equivalence classes | `=`, `==`, `=.`, `=:` |
| `<`, `>` | Order, sorting and extremal reductions | `<`, `>=`, `<:`, `>:`, `</`, `>/` |
| `\|` | Alternatives and delimiter-led transformations | `\| =>`, `\|:`, `\|\|`; standalone `\|` also denotes absolute value in expression position |
| `$` | Pipeline or tacit positional input | `$`, `$1`, `$2` |
| `;` | Reserved; delimiter only in historical source | No canonical callable meaning. |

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

[Operatoria](#operatoria-function-modifiers) belongs to the `@` family.
`@::`, `@>>`, `@>/`, `@>.` and `@//` are checked contextual application,
bind, traversal, composition and collection, respectively. `@~`, `@**`, `@#` and `@*:` construct function modifiers.
Repeated composition `@**` derives from power, and outer application
`@*:` from the Cartesian product. The explicit fork `@*` stays distinct.
`@[]` applies a function to successive full windows; `@>[]` fixes its
width and callback to make a reusable function.
Standalone `@>` remains retired. `~=` is recognized for diagnostics but
is not implemented and is not part of the canonical calculus. [Fluxus](#lazy-sequences-and-bounded-batches-fluxus) provides
namespace-qualified `stream.*` operations. Do not spell a lazy pull or
collector with an eager sequence symbol; the operations have different
evaluation boundaries.

### Canonical spelling and compatibility

Write standalone compound operators as one token. Separate adjacent independent
operators and operands: use `* .` for multiplication followed by an
identity branch, `* *` for two multiplications, `@ &f X` for application
to a reference and `@ &.field X` for application to a reified selector. Use `*.`,
`**`, `@&` and `@.` when the compound operator is intended. Preserve
the meaningful adjacency of `$1`, `.field`, `~a`, `:q`, `&f`,
`f/2` and `-2z`. These forms attach a position, label, type, reference,
arity or sign; they do not invent a new standalone operator. The tacit
capture `@=` likewise attaches `@` to `=` in tacit grammar rather than
introducing a standalone callable token. Use `@ #`
and `@ ~` where application to an independent operator is intended, and
`@* *` when multiplying in an explicit fork. Accepted compatibility tokenizations such as
`@.field` and `@&f` are not the preferred way to spell these calls.
Write `@[]` and `@>[]` without spaces for window application and
its modifier. Separate independent symbols, such as `@ []`, when
application punctuation and an empty bracket pair are intended.
Always separate the short prefix-window operator `@[` from its first
operand, as in `@[ &+/ XS`. The compact `@[:` still means application
`@` followed by the take operator `[:`: for example,
`cut : () -> ([z] -> [z]) => @[: 1n` returns a function taking one item.
`@][` is the block operator; write `@] [` for a suffix operator followed
by a separate opening bracket. The existing `@[]` wins over `@[`
when the closing bracket is adjacent: write `[&@[ ]` for a sequence
containing a prefix-window reference, or `[&@[]]` for a window reference.

| Compatibility spelling | Prefer in new source |
| --- | --- |
| `^ BASE N` | `** BASE N` (natural exponent); keep caret in result types and failure forms. |
| `^/ X` | Import `math` and use `math.sqrt X`. |
| `&: A B` | `*. A B` (pairwise product); `*: A B` is Cartesian product. |
| `@>~ F`, `@>^ N F`, `@># K F`, `@>* F` | `@~ F`, `@** N F`, `@# K F`, `@*: F`, respectively. Arity and behavior do not change. |
| `@? F G` in a unary tacit body | `F . G` for a known binary head; otherwise use an explicit fork with the identity branch. |
| `@* F G H` in a tacit body | `F G H` when F is a known binary head and the branch grouping is preserved; otherwise use the general fork. |
| `@. F G` inside a tacit body | `F G` when F is a known unary head and the branch grouping is preserved. Keep ordinary first-class `@.`. |
| Unqualified `take`, `drop`, `slice`, `flat`, `tr` | `[:`, `:]`, `sect`, `,.`, `\|:`, respectively. |

These preferences do not change the arity of `sect` or retire `rev`,
`form` or `dim`. The table is not a blind substitution rule: imports
and lexical shadowing matter, and a capture, nested branch or function
value is not necessarily a direct prefix head. Rewrite only when
construction, invocation and operand evaluation order stay the same. Use the historical policy
to read unmigrated programs. No new operator is assigned to `;`.

Use `flux migrate --to 0.42 FILE` on canonical **0.41** source; convert
earlier syntax to 0.41 first. Migrate local dependencies before their
importers. The command prints a checked candidate without writing or
running the program. It rewrites only authored modifier tokens, preserves
comments and literals, and adds boundaries wherever a new compound would
otherwise consume an independent older token. Already migrated source
should be passed to `flux fmt` or `flux check`, not interpreted as 0.41 again.

### Constantia source migration

`flux migrate --to 0.45 FILE` reads the root using canonical **0.41**
grammar and prints an equivalent candidate using the current grammar.
Use the earlier migrations for pre-Ordo source. The input version is not
guessed from whether parsing succeeds: an attached form such as `@**`
can be two independent tokens in 0.41 and one modifier in current source.
Use `flux check` for files already using Signa or later syntax.

Constantia includes the Signa modifier changes and rewrites resolved
builtin calls and references: `dim` and native `arr.shape` become `#.`,
`form` becomes `#*`, and native `arr.dot`, `arr.mul` and `arr.contract`
become `*/.`, `*/:` and `*/#`. These are spellings of the same checked
operations. User-defined names, source modules, comments and literals are
unchanged. Native aliases are resolved, but no import is removed. In
particular `arr.reshape` is **not** rewritten, since it takes a sequence
where `#*` accepts a sequence or an array. Named array forms remain
executable. Migration does not infer a different way to combine effects
or turn bind chains into `@>.`.

For an existing sequence of independent tokens, keep their boundary:
write `# .field X` to count a projected payload, `*/ .field X` to multiply
its elements, and `@* *` for a tacit fork whose combiner is multiplication.
These differ from the indivisible operators `#.`, `*/.` and `@**`.
The attached structural table type `#.{ field : z }` remains valid.
The command preserves its checked meaning, does not execute the source,
and never edits any file. Migrate local dependencies before importers.
Inspect the candidate, then run `flux fmt` and `flux check` on the result.

The help catalogue distinguishes callable operations and function
constructors from grammatical forms. For example, `flux doc '$'` explains
the pipeline/positional marker without presenting it as an operator with
an arity. The semicolon `;` is reserved, `@>` is retired,
`~=` is recognized but unimplemented,
and `~:` is not assigned to reversal. Use `rev` for reversal.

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
  ties to even; overflow is diagnosed, not infinity.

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
interchangeable merely because their fields coincide. Higher-kinded types
and GADTs are unavailable.

`?= VALUE =>` evaluates VALUE once, then runs the first matching indented
`PATTERN : BODY` arm with fresh immutable bindings. The arms must accept VALUE's
type and share an output type. Incomplete matches and unreachable arms
are rejected, including on nested finite alternatives.

Patterns: `_`, unqualified binders, visible fixed-arity constructors,
tuples `(P, Q)`, record fields `.{ field := P }`, optionals `?0`/`?1 P`,
Booleans `0b`/`1b`, unit `()`, and sequences. A record pattern may omit
fields. Constructor names take priority over ordinary binders; repeated
fields or binders in one arm are invalid.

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
is optional. Historical semicolon-separated fields require the historical
policy. Project fields with `.field` and tuple positions
with one-based selectors such as `.1`. A table projection yields a column
sequence; projection can infer an open field requirement.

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
`+/ X`, `*/ X`, `&&/ X` and `||/ X` have empty identities zero, one, true and
false, respectively. Numeric reductions use the checked domain.
`>/ X` and `</ X` return optional numeric extrema, absent on empty input.
`/: F SEED XS` folds from SEED; `\: F SEED XS` scans including SEED.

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
| `#. A`, `# A`, `,. A` | Inspect dimensions as `[n]`, count elements as `n`, or ravel to `[a]`, respectively. `dim` and `arr.shape` are equivalent to `#.`. |
| `.: COORDS A` | Return `?a` at one-based natural coordinates. Wrong coordinate count, zero or an out-of-range coordinate gives absence. For rank zero use `[]`. |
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

Output refinements require a static proof: for example, literal `form` or
`arr.reshape` shapes, permutations, trailing-axis broadcasts, reductions and
matrix or explicit axis contractions can establish dimensions. A result marked
with `_` requires proof of rank but not of that axis's size. If the compiler
cannot prove a result shape, leave the result dynamic. Ordinary runtime array
checks still apply; a shape proof alone does not establish volume, arithmetic
safety or resource admission. For a shaped Result the proof applies to the
annotated branch, not to whether that branch will occur. For example,
`lin.solve` returns a successful array with the shape of its vector or matrix
right-hand side, or an ordinary typed error such as `singular`.

```flux
<< "lin"
solve/2 : array[q | ~n ~n] -> array[q | ~n] -> array[q | ~n] ^ linerr =>
    lin.solve $1 $2
```

Known named references, partial applications, literal tuple applications and
recognised compositions can carry proven shapes through first-class calls.
A literal-rank modifier preserves its known array frame. Mapping a known
callback over Optional or Result carries its proof on the mapped branch. Arbitrary higher-order calls, other nested containers and
anonymous lambda annotations do not gain shape guarantees. `flux interface`
and `:sig` expose the checked shape contracts; the ordinary element-type scheme
is unchanged. See [matrix products](../examples/mathematics/matrix-products.flx).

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
Boolean `~`, `&&`, `||` and conversions `:n`, `:z`, `:d`, `:q`, `:r`.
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

`@[] W F XS` evaluates its operands once, from left to right. W is a
positive natural. After the operands have been evaluated, admit the
same full, overlapping windows as `arr.windows W XS`. Invoke F once per
window, from the first start position to the last, passing it an ordinary
sequence of W consecutive elements in source order. The step is one.
There is no padding, partial prefix or suffix, or block partitioning.
Zero width is a diagnostic. A width larger than the source length,
including every valid width for an empty source, yields an empty sequence
without calling F. Existing resource limits apply to window admission and
callback work.

F may return any checked value. Optionals and Results are collected as
values without unwrapping, and an action returned by F remains suspended.
A fatal callback error stops the traversal at the first failing window.
For a reusable function, prefer `&(@[] 3n +/)`; use `@=` to capture
computed configuration or callbacks at construction. The existing
`@>[] W F` still evaluates W and F when constructed and invokes no
callback until applied to a source sequence. A direct tacit body can
omit XS for a unary input, or specify a branch explicitly, as in
`roll/2 => @[] 3n +/ $2`. The [moving summaries example](../examples/tacit/windows.flx)
shows both the direct declaration and anonymous construction and compares
the separate dense-array operation.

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

Callbacks run once per slice, in the order above. A fatal callback error
stops traversal. A callback may return any checked value: its optionals
and Results remain payloads, and its actions stay suspended. These
operators neither infer a dense counterpart nor lift to arrays; the
existing `arr.@[]` continues to apply to full dense windows only.
The final source may be omitted in a unary tacit body, for example
`totals => @[ +/` or `chunk_totals => @][ 2n +/`. See
[sequence neighborhoods](../examples/tacit/neighborhoods.flx).

In canonical 0.47 source, an adjacent `@[` could instead start an
ordinary application whose first operand is a sequence literal. Keep
the older boundary by writing `@ [`. Use `flux migrate --to 0.48 FILE`
to print a checked candidate that inserts this space at affected
authored boundaries. It leaves `@[]`, `@[:`, comments, and literals
unchanged, and does not edit or execute any file. Migrate affected
dependencies first.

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

### Combined fallible actions

`!^ =>` constructs a suspended `!(a^e)` from its indented body; it runs
only by explicit execution or as the final entry. With no tail, success is unit;
otherwise the tail supplies success without flattening a result.

A line beginning with `! ACTION` at the body margin propagates failures from
`()^e` automatically; an infallible unit action is also accepted.
Bind or handle non-unit successes. This shorthand does not apply in
initializers, arguments, pipelines, arbitrary result-valued statements
or nested ordinary blocks. Explicit `^?`, `^:` and `^=` still apply;
nested suspended actions have independent boundaries.

Convert heterogeneous errors explicitly. An unconstrained error type
defaults to unit. The first propagated failure keeps its origin and
stops later statements without undoing completed effects. See
[fallible actions](../examples/io/fallible-actions.flx) and
[array-and-tacit script](../examples/mathematics/array-tacit-script.flx).

The final entry exits with status 0 for unit or a natural in 0–255,
directly or inside success. Uncaught failure exits 1 with a diagnostic
on stderr; recovered errors produce no terminal diagnostic. See
[stdin](../examples/io/streams.flx) and
[optionals](../examples/library/optionals.flx).

## Source modules and native namespaces

`<< "module" : alias` imports one namespace with an unambiguous alias.
A valid registry name or source basename supplies the default. Native
imports use the registry; source imports resolve relative `.flx` paths
from the importing file's canonical directory, not the working directory.
Dot and parent segments are allowed; absolute paths, remote downloads
and packages are not.

`>> (NAME, ...)` exports names. Public callables need complete
signatures, public values need annotations, and public nominal types
expose their schema or alternatives. Interfaces cannot expose private
nominal types. Exported function values remain values, requiring `@`
or `@@`. Export names and arities are discovered before parsing the
importer; types are checked after linking. Qualify public members
(including source types and constructors) with the import alias.
Private and transitive names are not implicitly re-exported.

A module can use a native alias and export its own typed wrapper:

```flux
<< "math" : m
>> (root)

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
and [relational operations](#relational-operations) for `df`.
`stat` is the canonical statistics namespace. Legacy statistics spellings
remain subject to their separate [compatibility contracts](#statistical-compatibility-operations).
`cor`, `stats.cor` and `statistics.cor` are recognized but not implemented; use
`stat.cor`. The `flux doc` index lists these and the unavailable `~=` separately
from canonical operations and historical spellings.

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

A polynomial is a homogeneous numeric sequence in ascending degree
order: `[a b c]` means a + bx + cx². Trailing zeros are removed from
inputs and outputs; they affect neither degree nor evaluation scale.
`[]` is zero. Coefficients and evaluation point share one numeric
domain; ordinary literal context applies, and explicit domains must
be converted to match.

| Operation | Contract |
| --- | --- |
| `poly.eval CS X` | Evaluate at X by Horner's rule. |
| `poly.add A B`, `poly.sub A B`, `poly.mul A B` | Coefficientwise addition and subtraction, or convolution for multiplication. Natural subtraction retains its usual underflow diagnostic. |
| `poly.deriv CS`, `poly.integ CS` | Differentiate, or integrate with integration constant zero. Integration of exact inputs returns rational coefficients; real input stays real. |
| `poly.degree CS` | Return the optional natural degree; any representation of zero has no degree. |

There is no lifting over polynomials; failures are numeric diagnostics.
**Reference implementation:** at most 100,000 coefficients, 1,000,000
convolution pairs, 4,000,000 weighted work units and 64 MiB of retained
wide output. See [polynomial operations](../examples/mathematics/polynomial-operations.flx).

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

Except for `lin.eye`, append `^linerr` to the success type.
`badshape` covers ranks or dimensions; `singular` covers LU, solve or
inverse; `nonposdef` covers symmetry or definiteness. `rankdef` and
`badtol` cover least-squares rank and tolerance. `nonfinite` covers a
nonfinite intermediate or output, even when the mathematical answer
fits binary64. `noconverge` is reserved for iterative methods.
Host resource failures remain fatal. When both modules are imported,
shared bare constructor names retain their `solvererr` meaning.
Use `lin.singular` or `num.singular` (or import aliases) in expressions
and patterns to identify the type.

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

#### Complex arithmetic

`cx` is distinct from real `r` and character `c`. Only explicit
`cx.make REAL IMAGINARY` (two reals) constructs it from components;
there is no literal suffix or implicit promotion. `cx.re Z`, `cx.im Z`,
`cx.abs Z` and `cx.arg Z` return the real part, imaginary part,
magnitude and principal argument (radians) as `r`, respectively. Argument
uses `atan2(im,re)` including signed zeros at the origin. `cx.conj Z`
returns `cx`. These functions are scalar; use `@:` over collections.

`+`, `-`, `*`, `/` take two complex operands and return `cx`, with
ordinary one-level lifting over sequences or arrays. Addition and
subtraction round as binary64. Multiplication and division round
each final component once, with exact zero components positive.
Division by complex zero and nonfinite outcomes are fatal. Equality
(including `==`) is componentwise and ignores the sign of zero.
There is no ordering, hashing, satisfaction of real/exact `num`,
or automatic CSV/JSON encoding. See
[complex rotations](../examples/mathematics/complex.flx).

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

See [distributions and streams](../examples/statistics/distributions-and-streams.flx).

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
| `stream.map F S`, `@: F S` | Map a unary function in pull order. Both use the same checked lazy plan, including first-class references with a stream operand. |
| `stream.filter P S` | Keep only items with a true predicate. |
| `stream.take N S` | Yield at most N items; zero never pulls. A limit prevents evaluation of an unrequested suffix, unlike the eager semantics of `query.limit`. |
| `stream.batch N S` | Yield consecutive sequences of at most N items. N must be positive and within the collection element limit. Emit a final nonempty partial batch. |
| `stream.foldwith F SEED S` | Fold incrementally with a curried callback `acc -> a -> acc`, in upstream order. Callback-first order matches `/:` and `arr.fold AXIS F SEED A`. |
| `stream.fold SEED F S` | The same stream fold with the original seed-first operand order. |
| `stream.collect S` | Materialize as `[a]`, subject to the configured element and memory limits. |

A callback may return an action as an ordinary value; stream execution does
not force it. Streams are opaque to printing, comparison and hashing. The
stage limit is 128 transformations per plan. Work (including rejected
items), exact sizes, tracked memory, live frames and cancellation stay
under the ordinary runtime policy. A streaming fold may visit more items
than may be materialized at once. An open unfold should be consumed through
`take` or an independently finite termination condition.

See [lazy sequences](../examples/basics/lazy-sequences.flx). File-backed
sources are not a part of the pure stream API. `arrow.fold` remains the
separate effectful IPC stream fold; incremental CSV and Parquet scans and
out-of-core relational operators are not provided here.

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
callbacks. DESC is Boolean and sort is stable. `query.join`, `query.left`,
`query.semi` and `query.anti` take two key functions followed by two plans.
`query.aggregate KEY SUMMARY Q` follows `df.agg`'s curried callback
contract. `query.window F Q` attaches one value per original row as a
positional pair, calling F on the whole table; `query.reshape F Q` defers
a whole-table transformation with a statically checked result schema.

`query.run Q` materializes the plan. `query.profile Q` (also `df.profile`)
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
stops the fold at that batch. There is no general external query scan,
Parquet stream folding or out-of-core sorting/join.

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

`@: F VALUE` maps an optional on presence and a result on success. It
retains the same context and error type, and does not flatten a callback's
returned context. Failures keep their original provenance. Neither form
runs a suspended action. Use `opt.bind` or `res.bind` when the callback
already returns the corresponding context. `@>>` selects the same bind
operation when its context is statically determined; standalone `@>` remains retired.

| Operation | Type |
|---|---|
| `opt.map F VALUE` | `(a->b) ?a -> ?b` |
| `opt.bind F VALUE` | `(a->?b) ?a -> ?b` |
| `opt.ap MF MX` | `?(a->b) ?a -> ?b` |
| `opt.collect VALUES` | `[?a] -> ?[a]` |
| `opt.traverse F XS` | `(a->?b) [a] -> ?[b]` |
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

Optional callbacks run on presence only; bind adds no wrapper.
`opt.result` evaluates ERROR normally and uses it on absence.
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

`@: F ACTION` has type `(a->b) !a -> !b`, like `act.map`. It constructs
a new suspension. Its callback and source action run only when the new
action is executed. An inner result is data, whether successful or
failed; use explicit propagation to handle it.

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
| `seq.ap FS XS` | `[a->b] [a] -> [b]` |
| `seq.bind F XS` | `(a->[b]) [a] -> [b]` |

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

#### Fallible action composition

Ordinary action bind passes the entire payload to its callback, even if
the payload is an error result. Ordinary action traversal with a
result-producing action returns `![b^e]`: a typed failure is one result
in the sequence, not a reason to skip subsequent callbacks or actions.
The symbolic `@>>` and `@>/` retain these outer-action meanings.

Use these qualified operations to stop at an inner typed failure:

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

These operations construct suspensions. Their arguments are evaluated
strictly at construction, but the operations do not invoke callbacks or
execute actions until forced. A bind chain keeps the same error type
throughout; convert errors explicitly if the stages use different types.
A fatal diagnostic is not converted into a result. Effects already
performed are not rolled back, and forcing the same suspension again
repeats its computation. See the
[fallible action pipelines example](../examples/io/fallible-action-pipelines.flx).

### Contextual calculus

In the schemata below, `_M_` stands for a single fixed context. It is
notation for this explanation only. It does not introduce a reserved
spelling or a constructor variable into Flux. Flux checks each concrete context
statically; it does not quantify over type constructors.

```text
pure : a -> _M_ a
map  : (a -> b) -> _M_ a -> _M_ b                 @:
apply: _M_ (a -> b) -> _M_ a -> _M_ b             @::
bind : (a -> _M_ b) -> _M_ a -> _M_ b             @>>
traverse : (a -> _M_ b) -> [a] -> _M_ [b]         @>/
```

For optionals, results, actions and sequences, the concrete introductions
are `?1 X`, `^1 X`, `act.pure X` and `[X]` respectively. A result keeps
its error type fixed. Map retains the callback output as payload, so an
optional-valued callback can make a nested optional; bind uses the
callback's returned optional as the continuation result. In a tacit body,
`@>> G F` composes contextual stages by applying F to the input, then
binding G to the result. It does not execute suspended actions. Mapping
also supports collections that do not have these bind semantics; the
symbolic traversal supports optional, result and action callbacks, not
sequence callbacks.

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

Run `flux` for a REPL, `flux --help` for options and `flux --version`
for the language draft and implementation version. Quote symbolic names
in the shell.

| CLI command | Purpose |
| --- | --- |
| `flux FILE [-- ARGS...]`, `flux run-hir FILE [-- ARGS...]` | Run a checked script; the latter explicitly requires checked HIR |
| `flux check FILE`, `flux hir FILE`, `flux interface FILE` | Check, inspect HIR or list exports without running the script |
| `flux fmt FILE`, `flux fmt --check FILE` | Print formatted source or check it without rewriting files |
| `flux migrate --to 0.41 FILE` | Print a checked 0.41 candidate; see [Ordo migration](#ordo-source-migration) |
| `flux migrate --to 0.42 FILE` | Print a checked Signa candidate from canonical 0.41 source; see [Symbolic families and migration](#symbolic-families-and-migration) |
| `flux migrate --to 0.45 FILE` | Print a checked Constantia candidate from canonical 0.41 source; see [Constantia source migration](#constantia-source-migration) |
| `flux migrate --to 0.48 FILE` | Print a checked Vicinitas candidate from canonical 0.47 source; see [Sequence neighborhoods](#sequence-neighborhoods-vicinitas) |
| `flux --historical-syntax COMMAND` | Explicitly admit historical source for this command and its imports |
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
Bare `:q` quits; `:q 5` is a Flux conversion. Terminal editing and
navigation use in-memory history. Finish an indented REPL submission
with a blank line. Piped input has no interactive prompts.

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
comment examples while showing help.

## Proposed and unimplemented

Static shape-indexed types, a package registry and native compilation
are unavailable. Checked deferred [queries](#deferred-queries-and-table-analytics)
and [IPC batch folding](#arrow-ipc-and-parquet) do not supply general
external streaming or out-of-core queries.
