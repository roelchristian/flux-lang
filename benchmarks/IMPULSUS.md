# Impulsus: private executable layout experiment (0.95.01)

The test-only prototype compares the current Rust instruction stream with
two alternative representations of the **same** admitted image. Nothing is
executed through either prototype, released as bytecode, or added to CLI
syntax. HIR admission and the production interpreter are unchanged.

| Representation | Hot cell | Provenance | Extended operand |
| --- | ---: | --- | --- |
| `Located` instruction | 32 bytes at the historical baseline | Inline `ExprId` | Inline |
| 8-byte word | 8 bytes | Parallel `u32` source IDs | Checked auxiliary index for a wide symbol or a call with a return PC |
| 16-byte word | 16 bytes | Inline `u32` source ID | Inline low and high words |

The narrow words retain the full live register, constant, call-site and
branch widths. Both versions round-trip their decoded streams back through
the independent executable verifier. A physically representable word is
not authority to execute it: in-range but incorrect provenance, out-of-
context registers or call sites, and invalid branch targets still fail
verification. The prototype checks unknown opcodes, unused bits, field
widths and the exact extended-table sequence before re-admission. The joined image
retains the full call-site ID and optional return PC in both layouts.
These codecs explicitly decline the newer root/action, recovery and
structural cells; they are not a general executable image format.

## Historical instruction storage

Linux x86-64, Rust 1.85, using the base image at `80b2439` and the tested
prototype. These are initialized buffer payload sizes, including the
variant-specific provenance and extended-symbol tables, but not capacity
slack, allocator headers, or shared constant, call-site, type, evidence
and diagnostic tables. They are not whole-image heap sizes or RSS.

| Admitted workload | Instructions | Current bytes | 8-byte hot | 8-byte provenance + extensions | 8-byte total | 16-byte total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Scalar recursion | 85 | 2,720 | 680 | 340 | 1,020 | 1,360 |
| Partial and indirect calls | 141 | 4,512 | 1,128 | 564 | 1,692 | 2,256 |
| Captured local | 10 | 320 | 80 | 40 | 120 | 160 |
| Checked match arms | 24 | 768 | 192 | 96 | 288 | 384 |
| **Total** | **260** | **8,320** | **2,080** | **1,040** | **3,120** | **4,160** |

Packing reduced *instruction and variant-specific auxiliary* bytes by 62.5%
(8-byte cells) or 50% (16-byte cells) on this corpus. The 8-byte prototype
adds one sequential provenance-table read per decoded cell, plus one
lookup per extended operand. This historical image had no extended
operands; the joined image can use them for verified call returns.
The test prints fresh layout counts for the image under test. The 16-byte
prototype adds no such table reads. These counts are accesses required by
the decoder, not hardware cache-miss measurements.

## Offset storage and hybrid widths

An 8-byte stream can keep instruction operands dense while placing source
offsets in a sequential array. That saves four attributable bytes per
decoded instruction versus the inline 16-byte format on these fixtures,
but fetching those offsets eagerly introduces an additional access.
The wider layout trades density for an inline source ID and room for
wide lexical identities, without an extra indirection. A future hybrid
could keep frequent cells narrow and place uncommon operands or provenance
in cold storage. It would need to measure the width/offset index too, and
independently validate that every branch still addresses an instruction
boundary. This experiment neither implements a hybrid nor predicts that
one would improve dispatch throughput.

## Reproduce

```console
cargo test --locked --lib impulsus -- --nocapture
cargo test --locked --release --lib impulsus_decode_only_scan -- --ignored --nocapture
```

The optional release test walks one already-admitted image in memory,
checks all decoded cells, warms up each representation, and rotates the
order across nine timing samples. The packed sweeps check word and
provenance fields on each cell; the current layout is a direct clone walk.
It excludes allocation, executable verification, dispatch, calls,
arithmetic and resource accounting. It is a decode-only microbenchmark,
not estimated steady-state dispatch or end-to-end interpreter timing.
A debug invocation checks the probe but deliberately withholds timings.

No production throughput, PMU, retired-instruction, cache behavior or
executable-binary-size improvement has been established. Do not select an
encoding, inline/cold policy, or superinstructions on these footprint
results alone. Active opcode/transition profiles, the Pondus accounting
contract and semantic differential benchmarks remain prerequisites.
