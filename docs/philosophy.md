# Flux design and development philosophy

Flux is an executable mathematical notation: a statically typed, tacit-first,
array-oriented functional language. Its primary use is exact mathematics and
analysis over finite structured data, with host input and output made explicit.

Its governing objective is maximum semantic expressivity through minimum
syntactic and conceptual machinery, under strong static and computational
guarantees.

## A shared computation model

Prefix notation and lexical arity determine application before type checking.
The checker selects the operation and verifies value, shape and contextual
contracts where they apply. Evaluation composes immutable transformations;
recoverable failures are values, and suspended actions cross the host boundary
only when explicitly executed. A collection abstraction may reuse the same
operation without erasing its ordering, demand or failure behavior.

The [fixed-grid calibration workflow](../examples/applications/exact-analytics/README.md)
uses these contracts together, and rejects well-typed CSV data whose coordinate
keys cannot substantiate the claimed matrix. The [Oeconomia workflows](../benchmarks/oeconomia/COMPOSITE.md)
measure notation separately from logical work: a shorter expression can
perform more work. Neither a finite corpus nor a compact example proves
universal substitutability, performance parity, or host isolation.

## I. Compositional primacy

Computation shall be expressed principally through the construction and
composition of functions. Tacit expression is the canonical idiom; named
parameters remain available wherever they improve clarity. New capabilities
should extend the existing calculus before introducing alternative paradigms.

## II. Symbolic economy

The language shall favour terse, systematic ASCII notation over natural-language
ceremony. Symbols shall represent fundamental, recurrent and general operations.
Related operations shall belong to coherent symbolic families. Specialised
vocabulary belongs principally to libraries.

## III. Grammatical regularity

Flux shall retain strict prefix application, lexically determinable arity and
unambiguous grammatical structure. Parsing shall remain independent of type
inference and runtime values. Equivalent computations should admit a clear
canonical expression. The language admits one current source grammar;
migration is an explicit source-conversion workflow, not a second mode of
ordinary execution.

## IV. Static certainty

Types, arity, contextual constraints and algebraic obligations shall be resolved
statically wherever possible. Inference shall eliminate redundant declarations
without concealing ambiguity. Invalid or unsupported computations shall be
rejected at the earliest sound stage.

## V. Mathematical fidelity

Exact computation shall be preferred wherever mathematically applicable.
Approximation, coercion and loss of precision shall be governed by explicit
contracts. Algebraic abstractions shall possess stated laws, including the
conditions under which those laws hold.

## VI. Functional integrity

Values and bindings shall be immutable by default. Pure computations shall
remain referentially transparent. Effects, observable mutation, recoverable
failure and resource obligations shall be represented through explicit, checked
abstractions. Effect execution shall remain discernible in source.

## VII. Structural computation

Flux shall treat arrays, sequences, records, tables and streams as first-class
objects of computation. Operations shall favour structural transformations over
elementwise orchestration while preserving meaningful distinctions between
computational domains.

## VIII. Orthogonality and restraint

A small number of general mechanisms shall replace proliferating special cases.
Extensions shall compose with existing mechanisms and preserve established
semantic distinctions. Mathematical sophistication alone is insufficient grounds
for admission.

## IX. Computational transparency

Evaluation order, strictness, failure, precision and resource behaviour shall
have defined contracts. Optimisation shall preserve observable semantics.
Implementation complexity may serve abstraction, but shall never dictate the
meaning of source.

## X. Constitutional development

Every extension shall demonstrate its necessity, generality, composability and
consistency with this contract. Consolidation and simplification shall take
precedence over feature accumulation. Specifications, implementation, tests and
documentation shall evolve together. A replacement shall identify what it
supersedes and retire it in the same development cycle, or state which
current semantic or measured performance requirement justifies retaining it.
A compatibility accommodation must identify its scope and retirement
condition. Independent verification is not a duplicate execution path.

Any departure from these principles requires an explicit amendment to this
contract.
