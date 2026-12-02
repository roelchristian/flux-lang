use crate::support::{flux, piped_output, TempDir};
use std::{fs, process::Output};

pub(super) fn repl_output(input: &str) -> Output {
    piped_output(&mut flux(), input.as_bytes())
}

fn repl(input: &str) -> (String, String) {
    let output = repl_output(input);
    assert!(output.status.success());
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn interpreter_alias_preserves_state_and_plain_piped_transcripts() {
    for args in [&[][..], &["repl"][..]] {
        let mut command = flux();
        command
            .args(args)
            .env("TERM", "xterm-256color")
            .env_remove("NO_COLOR");
        let output = piped_output(
            &mut command,
            b"seed := 40z\n+ seed 2z\n+ 1\n+ seed 3z\n:q\n",
        );
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "42 : z\n43 : z\n"
        );
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "<repl>:1:4: missing operand 2 of 2 for `+`\n"
        );
    }
}

#[test]
fn interpreter_command_takes_no_arguments_and_explicit_script_paths_still_run() {
    for args in [
        ["repl", "file.flx"].as_slice(),
        ["repl", "--", "argument"].as_slice(),
    ] {
        let output = flux().args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8(output.stderr).unwrap().contains("usage:"));
    }

    let directory = TempDir::new("interpreter-command-path");
    fs::write(directory.join("repl"), "! =>\n    7\n").unwrap();
    let output = flux()
        .current_dir(directory.path())
        .arg("./repl")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[test]
fn type_does_not_run_effects_and_conversion_is_not_quit() {
    let (out, err) = repl(":type ! io.print \"not executed\"\n:q 5\n- 5n 2n\n:q\n+ 10 20\n");
    assert!(err.is_empty(), "{err}");
    assert_eq!(out, "()^ioerr\n5 : q\n3 : n\n");
}

#[test]
fn help_history_replay_and_timing() {
    let (out, err) = repl(":help\n+ 2n 3n\n:type 8n\n:time * 2n 3n\n:history\n:replay 1\n:quit\n");
    assert!(err.is_empty(), "{err}");
    assert!(out.contains(":schema EXPR"));
    assert!(out.contains("5 : n\nn\n6 : n\nelapsed: "));
    assert!(out.contains("1  + 2n 3n\n2  * 2n 3n\n5 : n\n"));
}

#[test]
fn load_is_atomic_and_does_not_dispatch_a_script_entry() {
    let fixture = TempDir::new("repl");
    let declarations = fixture.join("declarations with spaces.flx");
    let script = fixture.join("script with spaces.flx");
    fs::write(&declarations, "seed:n := 8\n").unwrap();
    fs::write(
        &script,
        "poison:n := 2\n!^ =>\n    ! print \"not executed\"\n",
    )
    .unwrap();
    let (out, err) = repl(&format!(
        ":load \"{}\"\nseed\n:load {}\npoison\nseed\n:quit\n",
        declarations.display(),
        script.display(),
    ));
    assert!(out.contains("loaded "));
    assert_eq!(out.matches("8 : n").count(), 2);
    assert!(!out.contains("not executed"));
    assert!(
        err.contains("declarations only") && err.contains("poison"),
        "{err}"
    );
}

#[test]
fn schema_reports_rows_and_rejects_scalar_expressions() {
    let (out, err) = repl(concat!(
        "observation :: { name:s, amount:q }\n",
        "table:#observation := #[observation { name:=\"one\", amount:=2q }]\n",
        ":schema table\ntable\n:schema 2n\n:quit\n"
    ));
    assert!(
        out.contains("name") && out.contains("amount") && out.contains("#observation"),
        "{out}"
    );
    assert!(
        out.contains("name | amount\n") && out.contains("one  | 2"),
        "{out}"
    );
    assert!(err.contains(":schema expects a table; found n"), "{err}");
}

#[test]
fn inline_comments_preserve_submission_boundaries() {
    let (out, err) = repl("k := 7n -- declaration\n+ k 1n -- expression\n:quit\n");
    assert!(err.is_empty(), "{err}");
    assert_eq!(out, "8 : n\n");
}

#[test]
fn nested_multiline_comments_continue_input_and_never_submit_their_contents() {
    let (out, err) = repl(concat!(
        "{- standalone comment\n",
        "--- hidden documentation\n",
        ":quit\n",
        "{- nested -}\n",
        "\n",
        "-}\n",
        "k := 7n\n",
        "+ k {- inline\n",
        "} ] =>\n",
        "-} 1n\n",
        ":type + 1n {- command argument\n",
        "-} 2n\n",
        ":quit\n",
    ));
    assert!(err.is_empty(), "{err}");
    assert_eq!(out, "8 : n\nn\n");
}

#[test]
fn unfinished_multiline_comment_at_eof_reports_incomplete_input() {
    let (out, err) = repl("1n\n{- outer\n{- nested -}\n");
    assert_eq!(out, "1 : n\n");
    assert_eq!(err, "incomplete REPL submission at end of input\n");
}

#[test]
fn load_resolves_imports_relative_to_each_fragment_without_executing_actions() {
    let root = TempDir::new("repl-modules");
    let a = root.join("a");
    let b = root.join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    for (dir, n, alias, name) in [(&a, 3, "liba", "ax"), (&b, 8, "libb", "bx")] {
        fs::write(
            dir.join("lib.flx"),
            format!("<< \"io\"\n>> (x)\nx:n := {n}\nheld := io.print \"not executed\"\n"),
        )
        .unwrap();
        fs::write(
            dir.join("session.flx"),
            format!("<< \"lib.flx\" : {alias}\n{name}:n := {alias}.x\n"),
        )
        .unwrap();
    }
    let (out, err) = repl(&format!(
        ":load \"{}\"\n:load \"{}\"\n+ ax bx\n:quit\n",
        a.join("session.flx").display(),
        b.join("session.flx").display(),
    ));
    assert!(err.is_empty(), "{err}");
    assert!(out.ends_with("11 : n\n"), "{out}");
    assert!(!out.contains("not executed"), "{out}");
}

#[test]
fn repl_diagnostics_use_original_submission_and_keep_going() {
    let (out, stderr) = repl("+ 1\n+ 2 3\n:quit\n");
    assert_eq!(out, "5 : z\n");
    assert_eq!(stderr, "<repl>:1:4: missing operand 2 of 2 for `+`\n");
}

#[test]
fn repl_load_blames_the_imported_file_and_does_not_commit() {
    let dir = TempDir::new("repl-diagnostics");
    let main = dir.join("root.flx");
    let bad = dir.join("bad.flx");
    fs::write(&main, "hidden := 17\n<< \"./bad.flx\" : bad\n").unwrap();
    fs::write(&bad, ">> (f)\nf(x:z):z := + x\n").unwrap();
    let (out, stderr) = repl(&format!(":load \"{}\"\nhidden\n:quit\n", main.display()));
    assert!(out.is_empty(), "{out}");
    assert!(
        stderr.contains("bad.flx:2:16: missing operand 2 of 2 for `+`")
            && stderr.contains("unknown name or invalid expression token `hidden`"),
        "{stderr}"
    );
    let err = flux_lang::modules::load(&main).unwrap_err();
    let interactive = err.sources.diagnostic_interactive(&err.error);
    assert!(
        interactive.contains("bad.flx:2:16: missing operand 2 of 2 for `+`")
            && interactive.contains("\n  f(x:z):z := + x")
            && interactive.contains("prefix application starts here"),
        "{interactive}"
    );
}

#[test]
fn plain_script_arity_error_reports_the_written_import_alias() {
    let dir = TempDir::new("arity-diagnostics");
    let main = dir.join("root.flx");
    let lib = dir.join("lib.flx");
    fs::write(&main, "<< \"./lib.flx\" : local\nx := local.add 2\n").unwrap();
    fs::write(&lib, ">> (add)\nadd(x,y:z):z := + x y\n").unwrap();
    let output = flux()
        .args([std::ffi::OsStr::new("check"), main.as_os_str()])
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        !output.status.success() && output.stdout.is_empty(),
        "{stderr}"
    );
    assert!(
        stderr.ends_with("root.flx:2:17: missing operand 2 of 2 for `local.add`\n"),
        "{stderr}"
    );
    assert!(!stderr.contains('\0'), "{stderr:?}");
}

#[test]
fn resolver_keeps_qualified_script_diagnostic_and_rich_cycle_note() {
    use flux_lang::{
        diagnostic::Category,
        semantic::{prepare_modules, Mode, Policy},
    };
    let dir = TempDir::new("resolve-diagnostics");
    let path = dir.join("graph.flx");
    fs::write(&path, "a := b\nb := a\n").unwrap();
    let program = flux_lang::modules::load(&path).unwrap();
    let error = prepare_modules(
        &program.program,
        Mode::Script,
        Policy::TypedOnly,
        &program.module_inputs,
    )
    .unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::Resolution);
    let plain = program.diagnostic(&error);
    assert!(
        plain.ends_with("graph.flx:1:1: E0100: cyclic value dependency involving graph.a, graph.b"),
        "{plain}"
    );
    let rich = program.sources.diagnostic_interactive(&error);
    assert!(
        rich.contains("\n  a := b\n  ^\n  note: ")
            && rich.ends_with("graph.flx:2:1: `b` also participates in the cycle"),
        "{rich}"
    );
}
