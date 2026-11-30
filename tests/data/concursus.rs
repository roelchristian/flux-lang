use super::specialised_arrays::{equivalent, Outcome};
use flux_lang::{
    hir::{CoreOp, ExprKind, Target},
    hir_eval, parser,
    semantic::{prepare, Mode, Policy},
    types::{Prim, Type},
};

#[test]
fn composition_replays_each_child_occurrence_and_preserves_heterogeneous_zip_order() {
    equivalent(
        r#"
<< "stream" : s
zip : stream[n] -> stream[s] -> stream[(n,s)] := &s.zip
base := s.range 1n 3n
times := s.from ["one" "two"]
paired := @@ zip (base, times)
weave := s.interleave (s.range 1n 2n) (s.range 10n 3n)
joined := s.concat (s.take 2n base) (s.drop 1n base)
aliasing := s.zip base base
!^ =>
    ! print (s.collect paired, s.collect weave)
    ! print (s.collect joined, s.collect aliasing, s.collect aliasing)
"#,
        Outcome::Ok(
            "([(1, one) (2, two)], [1 10 2 11 12])\n([1 2 2 3], [(1, 1) (2, 2) (3, 3)], [(1, 1) (2, 2) (3, 3)])\n",
        ),
        &[],
    );
}

#[test]
fn cutoff_and_left_eof_suppress_unused_right_pulls() {
    equivalent(
        r#"
<< "stream" : s
bad(x:n):n := // 1n x
broken := s.map &bad (s.repeat 0n)
none : stream[n] := s.from []
safe := s.range 7n 3n
!^ =>
    ! print (s.collect (s.take 0n (s.zip broken broken)), s.collect (s.zip none broken))
    ! print (s.collect (s.take 2n (s.concat safe broken)), s.collect (s.take 1n (s.interleave safe broken)))
    ! print (s.collect (s.take 1n (s.scan &+ 9n (s.concat broken broken))))
    ! print (s.collect (s.zip (s.map &bad (s.from [1n 2n 0n])) (s.range 6n 1n)))
"#,
        Outcome::Ok("([], [])\n([7 8], [7])\n[9]\n[(1, 6)]\n"),
        &[],
    );
}

#[test]
fn zip_pulls_left_before_right_even_on_the_discarded_unpaired_left_item() {
    equivalent(
        r#"
<< "stream" : s
quotient(x:n):n := // 14n x
pair := s.zip (s.map &quotient (s.from [2n 0n])) (s.range 3n 1n)
!^ =>
    ! print (s.collect (s.take 1n pair))
    ! print (s.collect pair)
"#,
        Outcome::Fault {
            stdout: "[(7, 3)]\n",
            diagnostic: &["division by zero", "R0001"],
        },
        &[],
    );
}

#[test]
fn nested_graphs_flush_batches_in_order_and_recycle_cutoff_children() {
    let mut source = String::from(
        r#"<< "stream" : s
base := s.range 1n 6n
s0 := s.take 1n (s.interleave base base)
"#,
    );
    for i in 1..=9 {
        source.push_str(&format!("s{i} := s.concat s{} s{}\n", i - 1, i - 1));
    }
    source.push_str(
        r#"layers := s.concat (s.batch 3n (s.take 4n base)) (s.batch 2n (s.range 8n 3n))
!^ =>
    ! print (s.foldwith &+ 0n s9)
    ! print (s.collect (s.batch 3n layers))
"#,
    );
    equivalent(
        &source,
        Outcome::Ok("512\n[[[1 2 3] [4] [8 9]] [[10]]]\n"),
        &[("FLUX_MAX_ELEMENTS", "16"), ("FLUX_MAX_MEMORY", "32768")],
    );
}

#[test]
fn expanded_graph_limit_counts_alias_occurrences_before_any_pull() {
    let mut source = String::from(
        r#"<< "stream" : s
s0 := s.repeat 1n
"#,
    );
    for i in 1..=12 {
        source.push_str(&format!("s{i} := s.concat s{} s{}\n", i - 1, i - 1));
    }
    source.push_str("!^ =>\n    ! print (s.collect (s.take 0n s12))\n");
    equivalent(
        &source,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["stream plan source graph limit exceeded", "R0001"],
        },
        &[],
    );
}

#[test]
fn an_unproductive_left_child_cannot_evade_work_admission() {
    equivalent(
        r#"
<< "stream" : s
none(x:n):b := 0b
left := s.filter &none (s.repeat 1n)
!^ =>
    ! print (s.collect (s.take 1n (s.interleave left (s.repeat 2n))))
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["execution limit exhausted", "R0001"],
        },
        &[("FLUX_MAX_WORK", "400")],
    );
}

#[test]
fn zip_types_are_checked_independently_for_direct_and_reified_operations() {
    let source = r#"
<< "stream" : s
zip : stream[n] -> stream[b] -> stream[(n,b)] := &s.zip
pairs := s.zip (s.repeat 1n) (s.repeat 0b)
!^ =>
    ! print (s.collect (s.take 1n pairs))
"#;
    let ast = parser::parse_with_syntax(source, parser::SyntaxPolicy::Canonical).unwrap();
    let ready = prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
    let baseline = ready.hir().unwrap();
    for reference in [false, true] {
        let mut forged = baseline.clone();
        let node = forged.arena.iter_mut().find(|node| {
            matches!(&node.kind, ExprKind::Reference(Target::Builtin(CoreOp::StreamZip)) if reference)
                || matches!(&node.kind, ExprKind::Call(Target::Builtin(CoreOp::StreamZip), _) if !reference)
        }).unwrap();
        let mut output = &mut node.ty;
        if reference {
            for _ in 0..2 {
                let Type::Fun(_, next) = output else {
                    panic!("checked zip arrow")
                };
                output = next;
            }
        }
        *output = Type::Prim(Prim::B);
        let mut stdout = Vec::new();
        let error = hir_eval::run_with_output(&forged, &mut stdout).unwrap_err();
        assert!(stdout.is_empty() && error.message.contains("HIR stream operation"));
    }
}
