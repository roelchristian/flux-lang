//! Test-only executable encoding experiment. Neither representation is
//! executed, serialized, or allowed to bypass the independent verifier.
use super::*;
use crate::resolve::SymbolId;
use std::mem::{size_of, size_of_val};

const ENTER: u8 = 0;
const CONSTANT: u8 = 1;
const READ_FORMAL: u8 = 2;
const READ_GLOBAL: u8 = 3;
const READ_LEXICAL: u8 = 4;
const READ_CAPTURE: u8 = 5;
const READ_LEXICAL_WIDE: u8 = 6;
const READ_CAPTURE_WIDE: u8 = 7;
const REFERENCE: u8 = 8;
const RESOLVE: u8 = 9;
const CALL: u8 = 10;
const BRANCH_FALSE: u8 = 11;
const TAIL_ARM: u8 = 12;
const MOVE: u8 = 13;
const JUMP: u8 = 14;
const FINISH: u8 = 15;
const RETURN: u8 = 16;
const CALL_RESUME: u8 = 17;

#[repr(C)]
#[derive(Clone, Copy)]
struct Word8 {
    code: u8,
    flags: u8,
    reg: u16,
    operand: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Word16 {
    word: Word8,
    source: u32,
    upper: u32,
}

impl Word8 {
    /// Return larger operands separately. An extended call carries its full
    /// site and continuation PC, including zero and the largest u32.
    fn from_op(op: &Instruction) -> Option<(Self, Option<u64>)> {
        let mut wide = None;
        let (code, flags, reg, operand) = match *op {
            Instruction::Enter => (ENTER, 0, 0, 0),
            Instruction::Constant { dest, value } => (CONSTANT, 0, dest.0, value.0),
            Instruction::Read { dest, binding } => match binding {
                Binding::Formal(reg) => (READ_FORMAL, 0, dest.0, u32::from(reg.0)),
                Binding::Global(slot) => (READ_GLOBAL, 0, dest.0, slot.0),
                Binding::Lexical(symbol) | Binding::Capture { symbol, .. } => {
                    let (narrow, extended, flags) = match binding {
                        Binding::Capture { slot, .. } => (READ_CAPTURE, READ_CAPTURE_WIDE, slot),
                        _ => (READ_LEXICAL, READ_LEXICAL_WIDE, 0),
                    };
                    if let Ok(operand) = u32::try_from(symbol.0) {
                        (narrow, flags, dest.0, operand)
                    } else {
                        wide = Some(u64::try_from(symbol.0).ok()?);
                        (extended, flags, dest.0, 0)
                    }
                }
            },
            Instruction::Reference { dest, function } => (REFERENCE, 0, dest.0, function.0),
            Instruction::Resolve(site) => (RESOLVE, 0, 0, site.0),
            Instruction::Call {
                dest,
                site,
                resume: None,
            } => (CALL, 0, dest.0, site.0),
            Instruction::Call {
                dest,
                site,
                resume: Some(Pc(resume)),
            } => {
                wide = Some(u64::from(site.0) | (u64::from(resume) << 32));
                (CALL_RESUME, 0, dest.0, 0)
            }
            Instruction::BranchFalse { cond, next } => (BRANCH_FALSE, 0, cond.0, next.0),
            Instruction::TailArm => (TAIL_ARM, 0, 0, 0),
            Instruction::Move { dest, source } => (MOVE, 0, dest.0, u32::from(source.0)),
            Instruction::Jump(next) => (JUMP, 0, 0, next.0),
            Instruction::Finish(reg) => (FINISH, 0, reg.0, 0),
            Instruction::Return(reg) => (RETURN, 0, reg.0, 0),
            // This experiment deliberately does not encode structural,
            // root/action or recovery instructions yet.
            Instruction::Control(_)
            | Instruction::EnterRecoveryArm
            | Instruction::PrepareRootLocal { .. }
            | Instruction::StoreRootLocal { .. }
            | Instruction::Construct(_)
            | Instruction::Capture(_)
            | Instruction::Action(_)
            | Instruction::BeginTuple { .. }
            | Instruction::PushTuple { .. }
            | Instruction::FinishTuple { .. }
            | Instruction::Project { .. }
            | Instruction::ReadRootLocal { .. }
            | Instruction::SuspendBlock { .. }
            | Instruction::ForceBlock { .. }
            | Instruction::ConstructHostLeaf { .. }
            | Instruction::ForceHostLeaf { .. }
            | Instruction::WrapScalarResult { .. }
            | Instruction::RecoverScalarResult { .. } => return None,
        };
        Some((
            Self {
                code,
                flags,
                reg,
                operand,
            },
            wide,
        ))
    }

    fn is_wide(self) -> bool {
        matches!(
            self.code,
            READ_LEXICAL_WIDE | READ_CAPTURE_WIDE | CALL_RESUME
        )
    }

    fn decode(self, wide: impl FnOnce(u32) -> Option<u64>) -> Option<Instruction> {
        let Self {
            code,
            flags,
            reg,
            operand,
        } = self;
        let dest = Reg(reg);
        if flags != 0 && !matches!(code, READ_CAPTURE | READ_CAPTURE_WIDE) {
            return None;
        }
        Some(match code {
            ENTER if reg == 0 && operand == 0 => Instruction::Enter,
            CONSTANT => Instruction::Constant {
                dest,
                value: ConstId(operand),
            },
            READ_FORMAL => Instruction::Read {
                dest,
                binding: Binding::Formal(Reg(u16::try_from(operand).ok()?)),
            },
            READ_GLOBAL => Instruction::Read {
                dest,
                binding: Binding::Global(GlobalSlot(operand)),
            },
            READ_LEXICAL | READ_LEXICAL_WIDE | READ_CAPTURE | READ_CAPTURE_WIDE => {
                let symbol = if self.is_wide() {
                    let symbol = wide(operand)?;
                    if u32::try_from(symbol).is_ok() {
                        return None;
                    }
                    SymbolId(usize::try_from(symbol).ok()?)
                } else {
                    SymbolId(usize::try_from(operand).ok()?)
                };
                let binding = match code {
                    READ_LEXICAL | READ_LEXICAL_WIDE => Binding::Lexical(symbol),
                    _ => Binding::Capture {
                        slot: flags,
                        symbol,
                    },
                };
                Instruction::Read { dest, binding }
            }
            REFERENCE => Instruction::Reference {
                dest,
                function: FunctionId(operand),
            },
            RESOLVE if reg == 0 => Instruction::Resolve(CallId(operand)),
            CALL => Instruction::Call {
                dest,
                site: CallId(operand),
                resume: None,
            },
            CALL_RESUME => {
                let payload = wide(operand)?;
                Instruction::Call {
                    dest,
                    site: CallId(payload as u32),
                    resume: Some(Pc((payload >> 32) as u32)),
                }
            }
            BRANCH_FALSE => Instruction::BranchFalse {
                cond: dest,
                next: Pc(operand),
            },
            TAIL_ARM if reg == 0 && operand == 0 => Instruction::TailArm,
            MOVE => Instruction::Move {
                dest,
                source: Reg(u16::try_from(operand).ok()?),
            },
            JUMP if reg == 0 => Instruction::Jump(Pc(operand)),
            FINISH if operand == 0 => Instruction::Finish(dest),
            RETURN if operand == 0 => Instruction::Return(dest),
            _ => return None,
        })
    }
}

struct Code8 {
    words: Box<[Word8]>,
    provenance: Box<[u32]>,
    wide_operands: Box<[u64]>,
}

impl Code8 {
    fn encode(input: &[Located]) -> Option<Self> {
        if input.len() > MAX_CODE {
            return None;
        }
        let mut words = Vec::with_capacity(input.len());
        let mut provenance = Vec::with_capacity(input.len());
        let mut wide_operands = Vec::new();
        for located in input {
            let (mut word, wide) = Word8::from_op(&located.op)?;
            if let Some(symbol) = wide {
                word.operand = u32::try_from(wide_operands.len()).ok()?;
                wide_operands.push(symbol);
            }
            words.push(word);
            provenance.push(u32::try_from(located.source.0).ok()?);
        }
        Some(Self {
            words: words.into_boxed_slice(),
            provenance: provenance.into_boxed_slice(),
            wide_operands: wide_operands.into_boxed_slice(),
        })
    }

    fn decode(&self, source_count: usize) -> Option<Vec<Located>> {
        let mut output = Vec::new();
        self.scan(source_count, |located| output.push(located))?;
        Some(output)
    }

    fn scan(&self, source_count: usize, mut consume: impl FnMut(Located)) -> Option<()> {
        if self.words.len() > MAX_CODE
            || source_count > MAX_NODES
            || self.words.len() != self.provenance.len()
        {
            return None;
        }
        let mut next_wide = 0;
        for (&word, &source) in self.words.iter().zip(&self.provenance) {
            let source = checked_source(source, source_count)?;
            let op = word.decode(|at| {
                if usize::try_from(at).ok()? != next_wide {
                    return None;
                }
                let symbol = *self.wide_operands.get(next_wide)?;
                next_wide += 1;
                Some(symbol)
            })?;
            consume(Located { source, op });
        }
        (next_wide == self.wide_operands.len()).then_some(())
    }
}

struct Code16(Box<[Word16]>);

impl Code16 {
    fn encode(input: &[Located]) -> Option<Self> {
        if input.len() > MAX_CODE {
            return None;
        }
        let words = input
            .iter()
            .map(|located| {
                let (mut word, wide) = Word8::from_op(&located.op)?;
                let upper = if let Some(payload) = wide {
                    word.operand = payload as u32;
                    (payload >> 32) as u32
                } else {
                    0
                };
                Some(Word16 {
                    word,
                    source: u32::try_from(located.source.0).ok()?,
                    upper,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self(words.into_boxed_slice()))
    }

    fn decode(&self, source_count: usize) -> Option<Vec<Located>> {
        let mut output = Vec::new();
        self.scan(source_count, |located| output.push(located))?;
        Some(output)
    }

    fn scan(&self, source_count: usize, mut consume: impl FnMut(Located)) -> Option<()> {
        if self.0.len() > MAX_CODE || source_count > MAX_NODES {
            return None;
        }
        for word in &self.0 {
            if !word.word.is_wide() && word.upper != 0 {
                return None;
            }
            let source = checked_source(word.source, source_count)?;
            let op = word
                .word
                .decode(|low| Some((u64::from(word.upper) << 32) | u64::from(low)))?;
            consume(Located { source, op });
        }
        Some(())
    }
}

fn checked_source(source: u32, source_count: usize) -> Option<ExprId> {
    let source = usize::try_from(source).ok()?;
    (source < source_count).then_some(ExprId(source))
}

const RECURSION: &str = r#"
seed := 3n
plus(a: n, b: n): n := + a b
walk(x: n): n := ? =>
    = x 0n : seed
    = x 1n : plus x seed
    _ : plus x (walk (- x 1n))
answer := walk 5n
"#;
const VOCATIO: &str = include_str!("../../../../tests/fixtures/functions/indirect-calls.flx");
const CAPTURA: &str = include_str!("../../../../tests/fixtures/embedding/captured-callback.flx");
const MATCHING: &str =
    include_str!("../../../../tests/fixtures/effects/continuatio/match_scalar.flx");

fn checked_image(source: &str, islands: bool, run: impl FnOnce(ExecutionIr<'_>, ExecutableModule)) {
    let parsed = crate::parser::parse(source).unwrap();
    let prepared = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let result = if islands {
        ExecutableModule::admit_islands(ir)
    } else {
        ExecutableModule::admit(ir)
    };
    run(ir, result.unwrap().expect("admitted executable cohort"));
}

/// Print attributable bytes, not a whole heap or process RSS. Side tables
/// shared without change (constant pool, type/evidence, function descriptions
/// and diagnostic entries) are not charged to any alternative.
#[test]
fn impulsus_layout_accounting_and_independent_roundtrip() {
    assert_eq!(size_of::<Word8>(), 8);
    assert_eq!(size_of::<Word16>(), 16);
    println!(
        "layout\tinstruction={}\tlocated={}\tword8={}\tword16={}",
        size_of::<Instruction>(),
        size_of::<Located>(),
        size_of::<Word8>(),
        size_of::<Word16>()
    );
    println!("workload\tinstructions\tlocated_bytes\tcompact8_hot\tcompact8_provenance\tcompact8_extended\tcompact8_total\tcompact16_total\tcompact8_side_reads_per_scan\tcompact16_side_reads_per_scan");
    // Native Sum/Count are representable. Group keeps these encoding-only
    // probes deliberately partial; structural instructions remain unencoded.
    let mixed_arms = MATCHING.replace("[] : 7z", "[] : :z (# (=: &| [7z]))");
    let captured_reads = CAPTURA.replace("# unrelated", "# (=: &| unrelated)");
    checked_image(MATCHING, true, |_, image| {
        assert!(Code8::encode(&image.code).is_none());
        assert!(Code16::encode(&image.code).is_none());
    });
    checked_image(CAPTURA, true, |_, image| {
        assert!(Code8::encode(&image.code).is_none());
        assert!(Code16::encode(&image.code).is_none());
    });
    for (name, source, islands) in [
        ("recursive_scalar", RECURSION, false),
        ("partial_and_indirect", VOCATIO, false),
        ("captured_local", captured_reads.as_str(), true),
        ("mixed_reference_match_arms", mixed_arms.as_str(), true),
    ] {
        checked_image(source, islands, |ir, mut image| {
            let compact8 = Code8::encode(&image.code).unwrap();
            let compact16 = Code16::encode(&image.code).unwrap();
            let n = image.code.len();
            let hot = size_of_val(compact8.words.as_ref());
            let provenance = size_of_val(compact8.provenance.as_ref());
            let extended = size_of_val(compact8.wide_operands.as_ref());
            println!(
                "{name}\t{n}\t{}\t{hot}\t{provenance}\t{extended}\t{}\t{}\t{}\t0",
                size_of_val(image.code.as_slice()),
                hot + provenance + extended,
                size_of_val(compact16.0.as_ref()),
                n + compact8.wide_operands.len()
            );
            for decoded in [
                compact8.decode(image.sources.len()),
                compact16.decode(image.sources.len()),
            ] {
                let decoded = decoded.unwrap();
                assert_eq!(decoded, image.code);
                let original = std::mem::replace(&mut image.code, decoded);
                verify::module(ir, &image).unwrap();
                image.code = original;
            }
        });
    }
}

#[test]
fn impulsus_supported_opcode_and_full_operand_boundaries_roundtrip() {
    let reg = Reg(u16::MAX);
    let mut ops = vec![
        Instruction::Enter,
        Instruction::Constant {
            dest: reg,
            value: ConstId(u32::MAX),
        },
        Instruction::Read {
            dest: reg,
            binding: Binding::Formal(reg),
        },
        Instruction::Read {
            dest: reg,
            binding: Binding::Global(GlobalSlot(u32::MAX)),
        },
        Instruction::Read {
            dest: reg,
            binding: Binding::Lexical(SymbolId(u32::MAX as usize)),
        },
        Instruction::Read {
            dest: reg,
            binding: Binding::Capture {
                slot: u8::MAX,
                symbol: SymbolId(u32::MAX as usize),
            },
        },
        Instruction::Reference {
            dest: reg,
            function: FunctionId(u32::MAX),
        },
        Instruction::Resolve(CallId(u32::MAX)),
        Instruction::Call {
            dest: reg,
            site: CallId(u32::MAX),
            resume: None,
        },
        Instruction::Call {
            dest: reg,
            site: CallId(u32::MAX),
            resume: Some(Pc(u32::MAX)),
        },
        Instruction::Call {
            dest: reg,
            site: CallId(0),
            resume: Some(Pc(0)),
        },
        Instruction::BranchFalse {
            cond: reg,
            next: Pc(u32::MAX),
        },
        Instruction::TailArm,
        Instruction::Move {
            dest: reg,
            source: reg,
        },
        Instruction::Jump(Pc(u32::MAX)),
        Instruction::Finish(reg),
        Instruction::Return(reg),
    ];
    if usize::BITS > 32 {
        ops.extend([
            Instruction::Read {
                dest: reg,
                binding: Binding::Lexical(SymbolId(usize::MAX)),
            },
            Instruction::Read {
                dest: reg,
                binding: Binding::Capture {
                    slot: u8::MAX,
                    symbol: SymbolId(usize::MAX),
                },
            },
        ]);
    }
    let input: Vec<_> = ops
        .into_iter()
        .enumerate()
        .map(|(i, op)| Located {
            source: ExprId(i),
            op,
        })
        .collect();
    let a = Code8::encode(&input).unwrap();
    let b = Code16::encode(&input).unwrap();
    assert_eq!(a.decode(input.len()).unwrap(), input);
    assert_eq!(b.decode(input.len()).unwrap(), input);
    assert_eq!(a.wide_operands.len(), if usize::BITS > 32 { 4 } else { 2 });
    if usize::BITS > 32 {
        let input = [Located {
            source: ExprId(usize::MAX),
            op: Instruction::Enter,
        }];
        assert!(Code8::encode(&input).is_none());
        assert!(Code16::encode(&input).is_none());
    }
}

#[test]
fn impulsus_rejects_bad_layout_provenance_references_and_semantics() {
    checked_image(RECURSION, false, |ir, mut image| {
        let source_count = image.sources.len();
        let mut narrow = Code8::encode(&image.code).unwrap();
        narrow.words[0].code = u8::MAX;
        assert!(narrow.decode(source_count).is_none());
        narrow.words[0].code = ENTER;
        narrow.words[0].flags = 1;
        assert!(narrow.decode(source_count).is_none());
        narrow.words[0].flags = 0;
        narrow.wide_operands = Box::new([u64::MAX]);
        assert!(narrow.decode(source_count).is_none());
        narrow.wide_operands = Box::new([]);
        narrow.provenance[0] = source_count as u32;
        assert!(narrow.decode(source_count).is_none());
        narrow.provenance = Box::new([]);
        assert!(narrow.decode(source_count).is_none());

        let mut inline = Code16::encode(&image.code).unwrap();
        inline.0[0].upper = 1;
        assert!(inline.decode(source_count).is_none());
        inline.0[0].upper = 0;
        inline.0[0].source = source_count as u32;
        assert!(inline.decode(source_count).is_none());
        // Physically representable, but the semantic verifier still owns
        // control-flow, callback evidence and register/program membership.
        for code in [BRANCH_FALSE, READ_FORMAL, CALL] {
            let mut inline = Code16::encode(&image.code).unwrap();
            let at = inline
                .0
                .iter_mut()
                .find(|word| word.word.code == code)
                .unwrap();
            at.word.operand = if code == READ_FORMAL {
                u32::from(u16::MAX)
            } else {
                u32::MAX
            };
            let decoded = inline.decode(source_count).unwrap();
            let original = std::mem::replace(&mut image.code, decoded);
            assert!(verify::module(ir, &image).is_err());
            image.code = original;
        }
        let mut forged_return = Code16::encode(&image.code).unwrap();
        let call = forged_return
            .0
            .iter_mut()
            .find(|word| word.word.code == CALL_RESUME)
            .expect("reviewed scalar call with return PC");
        call.upper ^= 1;
        let decoded = forged_return.decode(source_count).unwrap();
        let original = std::mem::replace(&mut image.code, decoded);
        assert!(verify::module(ir, &image).is_err());
        image.code = original;

        let mut in_range = Code8::encode(&image.code).unwrap();
        in_range.provenance[0] = (in_range.provenance[0] + 1) % source_count as u32;
        let original = std::mem::replace(&mut image.code, in_range.decode(source_count).unwrap());
        assert!(verify::module(ir, &image).is_err());
        image.code = original;
        verify::module(ir, &image).unwrap();
    });

    if usize::BITS > 32 {
        let wide = [Located {
            source: ExprId(0),
            op: Instruction::Read {
                dest: Reg(0),
                binding: Binding::Lexical(SymbolId(usize::MAX)),
            },
        }];
        let mut invalid = Code8::encode(&wide).unwrap();
        invalid.words[0].operand = 1;
        assert!(invalid.decode(1).is_none());
        invalid.words[0].operand = 0;
        invalid.wide_operands[0] = 1;
        assert!(invalid.decode(1).is_none());
        let mut invalid = Code16::encode(&wide).unwrap();
        invalid.0[0].upper = 0;
        assert!(invalid.decode(1).is_none());
    }
}

#[test]
fn impulsus_declines_unencoded_action_recovery_and_structural_cells() {
    for op in [
        Instruction::EnterRecoveryArm,
        Instruction::ForceBlock {
            dest: Reg(0),
            action: Reg(1),
            function: FunctionId(1),
        },
        Instruction::RecoverScalarResult {
            dest: Reg(0),
            result: Reg(1),
            handler: ExprId(0),
            success: Pc(1),
        },
        Instruction::Project {
            dest: Reg(0),
            operand: Reg(1),
            field_slot: 0,
        },
    ] {
        let input = [
            Located {
                source: ExprId(0),
                op: Instruction::Enter,
            },
            Located {
                source: ExprId(0),
                op,
            },
        ];
        assert!(Code8::encode(&input).is_none());
        assert!(Code16::encode(&input).is_none());
    }
}

/// Deliberately not an execution benchmark: this scans and decodes already
/// admitted cells, voiding dispatch, callbacks and host/resource interactions.
#[test]
#[ignore = "developer timing; run in an isolated release build"]
fn impulsus_decode_only_scan() {
    use std::{hint::black_box, time::Instant};
    checked_image(VOCATIO, false, |_, image| {
        let a = Code8::encode(&image.code).unwrap();
        let b = Code16::encode(&image.code).unwrap();
        let layouts = ["located", "compact8", "compact16"];
        let n = image.code.len();
        let rounds = 4_096;
        let sweep = |mode| {
            let mut sum = 0usize;
            let mut consume = |located: Located| {
                let located = black_box(located);
                sum = sum.wrapping_add(located.source.0);
            };
            match mode {
                0 => black_box(&image.code).iter().cloned().for_each(consume),
                1 => black_box(&a)
                    .scan(image.sources.len(), &mut consume)
                    .unwrap(),
                2 => black_box(&b)
                    .scan(image.sources.len(), &mut consume)
                    .unwrap(),
                _ => unreachable!(),
            }
            black_box(sum)
        };
        let expected = sweep(0);
        assert_eq!(sweep(1), expected);
        assert_eq!(sweep(2), expected);
        if cfg!(debug_assertions) {
            println!("Debug-mode smoke only; timing is not retained.");
            return;
        }
        for _ in 0..128 {
            for mode in 0..3 {
                black_box(sweep(mode));
            }
        }
        let mut samples = [Vec::new(), Vec::new(), Vec::new()];
        for trial in 0..9 {
            for slot in 0..3 {
                let mode = (trial + slot) % 3;
                let start = Instant::now();
                for _ in 0..rounds {
                    black_box(sweep(mode));
                }
                samples[mode].push(start.elapsed().as_nanos());
            }
        }
        for (mode, name) in layouts.iter().enumerate() {
            samples[mode].sort_unstable();
            let median_scan_ns = samples[mode][samples[mode].len() / 2] as f64 / rounds as f64;
            println!(
                "{name}\tmedian_scan_ns={median_scan_ns:.2}\tns_per_cell={:.2}",
                median_scan_ns / n as f64
            );
        }
    });
}
