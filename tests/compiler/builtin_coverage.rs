use super::{run_script, script};
use crate::support::{canonical_flux, flux};
use flux_lang::builtins::{Availability, REGISTRY};
use std::{collections::BTreeSet, fs};

const PRELUDE: &str = r#"
<< "io"
<< "math"
<< "df"
<< "arr"
key(x:z):z := % x 2
rs :: { k:z, value:z }
rows:#rs := #[rs { k := 1, value := 2 } rs { k := 1, value := 3 }]
summ(k:z,t:#rs) := .{ k := k, count := # t }
"#;

type Case = (&'static str, &'static str, &'static str);

const ARITHMETIC: &[Case] = &[
    ("+", "+ [1 2] 3", "[4 5]"),
    ("-", "- 7 2", "5"),
    ("*", "* 3 4", "12"),
    ("/", "/ 3 4", "3/4"),
    (
        "math.div",
        "(^= math.div 3q 0q =>\n    divzero : 7q\n    range : 9q\n)",
        "7",
    ),
    ("//", "// 7 3", "2"),
    ("%", "% 7 3", "1"),
    ("**", "** 2 4", "16"),
    ("-:", "-: 4", "-4"),
    ("math.sqrt", "math.sqrt 81", "9"),
    (
        "math.sqrt_checked",
        "math.sqrt_checked (/ 81q 16q)",
        "ok 2.25",
    ),
    ("math.ln_checked", "math.ln_checked 1r", "ok 0"),
    ("math.log_checked", "math.log_checked 1r 2r", "err range"),
    ("math.exp_checked", "math.exp_checked 1000r", "err range"),
    ("|", "| -4", "4"),
    (":n", ":n 4z", "4"),
    (":z", ":z 4n", "4"),
    (":q", ":q 0.5r", "1/2"),
    (":d", ":d 1z", "1"),
    ("math.quantize", "math.quantize 2n (/ 1z 3z)", "0.33"),
    (":r", ":r 0.5q", "0.5"),
    (":cx", ":cx 0.5q", "cx(0.5, 0)"),
];

const LOGIC: &[Case] = &[
    ("<", "< 2 3", "1b"),
    ("<=", "<= 3 3", "1b"),
    (">", "> 3 2", "1b"),
    (">=", ">= 3 3", "1b"),
    ("=", "= [1 2] 2", "[0b 1b]"),
    ("/=", "/= 1 2", "1b"),
    ("==", "== [1 2] [2 1]", "0b"),
    ("~", "~ 1b", "0b"),
    ("&&", "&& 1b 0b", "0b"),
    ("||", "|| 1b 0b", "1b"),
    ("&&/", "&&/ [1b 1b]", "1b"),
    ("||/", "||/ [0b 1b]", "1b"),
    ("?0", "?? 2z ?0", "2"),
    ("?1", "?1 5z", "?1 5"),
    ("?+", "?+ (?1 5z)", "1b"),
    ("??", "?? (/ 1q 0q) (?1 5q)", "5"),
    ("?!", "?! (?1 5z)", "5"),
];

const ACTION_CONTEXTS: &[Case] = &[
    ("act.pure", "! (act.pure 4z)", "4"),
    ("act.map", "! (act.map &inc (act.pure 4z))", "5"),
    (
        "act.map_result",
        "! (act.map_result &inc (act.pure ready_arg))",
        "ok 5",
    ),
    (
        "act.map_result",
        "! (act.map_result &inc (act.pure failed_arg))",
        "err missing",
    ),
    ("act.ap", "! (act.ap (act.pure &inc) (act.pure 4z))", "5"),
    ("act.join", "! (act.join (act.pure (act.pure 4z)))", "4"),
    (
        "act.lift2",
        "! (act.lift2 &- (act.pure 4z) (act.pure 1z))",
        "3",
    ),
    ("act.bind", "! (act.bind &plus_ten (act.pure 4z))", "14"),
    (
        "act.collect",
        "! (act.collect [act.pure 3z act.pure 4z])",
        "[3 4]",
    ),
    (
        "act.traverse",
        "! (act.traverse &plus_ten [3z 4z])",
        "[13 14]",
    ),
    (
        "act.bind_result",
        "! (act.bind_result &result_plus_ten (act.pure ready_arg))",
        "ok 14",
    ),
    (
        "act.traverse_result",
        "! (act.traverse_result &result_plus_ten [3z 4z])",
        "ok [13 14]",
    ),
    (
        "act.ap_result",
        "! (act.ap_result (act.pure ready_fn) (act.pure ready_arg))",
        "ok 5",
    ),
    (
        "act.collect_result",
        "! (act.collect_result [act.pure ready_arg act.pure ready_arg])",
        "ok [4 4]",
    ),
    (
        "act.map_optional",
        "! (act.map_optional &inc (act.pure (?1 4z)))",
        "?1 5",
    ),
    (
        "act.bind_optional",
        "! (act.bind_optional &optional_plus_ten (act.pure (?1 4z)))",
        "?1 14",
    ),
    (
        "act.ap_optional",
        "! (act.ap_optional (act.pure (?1 &inc)) (act.pure (?1 4z)))",
        "?1 5",
    ),
    (
        "act.traverse_optional",
        "! (act.traverse_optional &optional_plus_ten [3z 4z])",
        "?1 [13 14]",
    ),
    (
        "act.collect_optional",
        "! (act.collect_optional [act.pure (?1 3z) act.pure (?1 4z)])",
        "?1 [3 4]",
    ),
    ("actres.pure", "! unwrap_fixed (actres.pure 4z)", "ok 4"),
    (
        "actres.map",
        "! actres.unwrap (actres.map &inc wrapped_res)",
        "ok 5",
    ),
    (
        "actres.ap",
        "! actres.unwrap (actres.ap wrapped_res_fn wrapped_res)",
        "ok 5",
    ),
    (
        "actres.bind",
        "! actres.unwrap (actres.bind &wrapped_res_next wrapped_res)",
        "ok 14",
    ),
    (
        "actres.traverse",
        "! actres.unwrap (actres.traverse &wrapped_res_next [3z 4z])",
        "ok [13 14]",
    ),
    (
        "actres.collect",
        "! actres.unwrap (actres.collect [wrapped_res wrapped_res])",
        "ok [4 4]",
    ),
    (
        "actres.wrap",
        "! actres.unwrap (actres.wrap (act.pure ready_arg))",
        "ok 4",
    ),
    ("actres.unwrap", "! actres.unwrap wrapped_res", "ok 4"),
    (
        "actres.lift",
        "! unwrap_fixed (actres.lift (act.pure 4z))",
        "ok 4",
    ),
    (
        "actres.from_result",
        "! actres.unwrap (actres.from_result ready_arg)",
        "ok 4",
    ),
    (
        "actres.recover",
        "! actres.unwrap (actres.recover &recover_res wrapped_res_err)",
        "ok 4",
    ),
    ("actopt.pure", "! actopt.unwrap (actopt.pure 4z)", "?1 4"),
    (
        "actopt.map",
        "! actopt.unwrap (actopt.map &inc wrapped_opt)",
        "?1 5",
    ),
    (
        "actopt.ap",
        "! actopt.unwrap (actopt.ap wrapped_opt_fn wrapped_opt)",
        "?1 5",
    ),
    (
        "actopt.bind",
        "! actopt.unwrap (actopt.bind &wrapped_opt_next wrapped_opt)",
        "?1 14",
    ),
    (
        "actopt.traverse",
        "! actopt.unwrap (actopt.traverse &wrapped_opt_next [3z 4z])",
        "?1 [13 14]",
    ),
    (
        "actopt.collect",
        "! actopt.unwrap (actopt.collect [wrapped_opt wrapped_opt])",
        "?1 [4 4]",
    ),
    (
        "actopt.wrap",
        "! actopt.unwrap (actopt.wrap (act.pure (?1 4z)))",
        "?1 4",
    ),
    ("actopt.unwrap", "! actopt.unwrap wrapped_opt", "?1 4"),
    (
        "actopt.lift",
        "! actopt.unwrap (actopt.lift (act.pure 4z))",
        "?1 4",
    ),
    (
        "actopt.from_optional",
        "! actopt.unwrap (actopt.from_optional (?1 4z))",
        "?1 4",
    ),
    (
        "actopt.recover",
        "! actopt.unwrap (actopt.recover &recover_opt wrapped_opt_absent)",
        "?1 4",
    ),
    ("@:", "! (@: &inc (act.pure 4z))", "5"),
    ("@:", "! (@ (@ action_map &inc) (act.pure 7z))", "8"),
];

const DERIVED_SCANS: &[Case] = &[
    ("\0derivatio.scan", r#"diff\ [10z 2z 3z]"#, "[10 8 5]"),
    (
        "\0derivatio.scan-axis",
        r#",. (diff\[1] (form [2n 2n] [10z 2z 3z 4z]))"#,
        "[10 2 7 -2]",
    ),
];

const CANONICAL_SYMBOLIC: &[Case] = &[
    (":[]", ":[] [|[1z 2z] [3z 4z]]", "[1 2 3 4]"),
    ("!<", "! (!< (! =>\n        ?1 4z\n    ))", "?1 4"),
    ("!>", "! (!> (!< (! =>\n        ?1 4z\n    )))", "?1 4"),
    ("\0comprehensio.dictionary", "# #{. : * . . ; [2z 3z]}", "2"),
    ("\0comprehensio.rows", "# #[(.1, .2) ; [(1z, 2z)]]", "1"),
    ("\0textus.scalar", r#"$"integer {7z}""#, "integer 7"),
    ("\0textus.format", r#"@ &"{:z:>3}" 7z"#, "  7"),
    (
        "@1",
        "=>\n        injected : ?z := @1 4z\n        injected",
        "?1 4",
    ),
    (
        "\0monas.sequence-pure",
        "=>\n        inject : z -> [z] := &@1\n        @ inject 4z",
        "[4]",
    ),
    (
        "=:/",
        ".summary =:/ .k (+/ .value) #[.{k := 1z, value := 2z} .{k := 1z, value := 3z} .{k := 2z, value := 4z}]",
        "[5 4]",
    ),
    ("@//", "@// [?1 3z ?1 4z]", "?1 [3 4]"),
    ("@[]", "@[] 2n &+/ [1z 2z 3z]", "[3 5]"),
    ("@[", "@[ &+/ [1z 2z 4z]", "[1 3 7]"),
    ("@]", "@] &+/ [1z 2z 4z]", "[7 6 4]"),
    ("@][", "@][ 2n &+/ [1z 2z 4z]", "[3 4]"),
    (
        "arr.@[]",
        ",. (arr.@[] [1n] [2n] &(+/ ,.) (#* [3n] [1z 2z 3z]))",
        "[3 5]",
    ),
    (
        "arr.sum_axis",
        ",. (+/[1] (#* [2n 2n] [1z 2z 3z 4z]))",
        "[4 6]",
    ),
];

const PURE_CONTEXTS: &[Case] = &[
    ("@::", "@:: (?1 &inc) (?1 4z)", "?1 5"),
    ("@>>", "@>> &maybe (?1 4z)", "?1 5"),
    ("@>/", "@>/ &maybe [4z 7z]", "?1 [5 8]"),
    // This identity is reached through the written modifier, never an import.
    ("iter.repeat", "@ (@** 3n &inc) 2z", "5"),
    ("opt.or_else", "opt.or_else &fallback ?0", "?1 9"),
    ("opt.filter", "opt.filter &positive (?1 -2z)", "?0"),
    ("opt.fold", "opt.fold &empty_value &inc (?1 4z)", "5"),
    ("opt.join", "opt.join (?1 (?1 4z))", "?1 4"),
    ("opt.zip", "opt.zip (?1 4z) (?1 9z)", "?1 (4, 9)"),
    ("opt.guard", "opt.guard 1b", "?1 ()"),
    ("opt.ap", "opt.ap (?1 &inc) (?1 4z)", "?1 5"),
    ("opt.collect", "opt.collect [?1 3z ?1 4z]", "?1 [3 4]"),
    ("opt.traverse", "opt.traverse &maybe [3z 4z]", "?1 [4 5]"),
    ("res.join", "res.join nested_ready", "ok 4"),
    ("seq.join", "seq.join [[1z] [] [2z 3z]]", "[1 2 3]"),
    ("opt.lift2", "opt.lift2 &- (?1 4z) (?1 1z)", "?1 3"),
    ("res.lift2", "res.lift2 &+ ready_arg ready_arg", "ok 8"),
    ("seq.lift2", "seq.lift2 &- [10z 20z] [1z 2z]", "[9 8 19 18]"),
    ("res.ap", "res.ap ready_fn ready_arg", "ok 5"),
    ("res.traverse", "res.traverse &success [3z 4z]", "ok [4 5]"),
    ("res.bimap", "res.bimap &inc &code failed_arg", "err 23"),
    ("seq.ap", "seq.ap [&inc &halve] [4z 6z]", "[5 7 2 3]"),
    ("seq.bind", "seq.bind &twice [3z 4z]", "[3 3 4 4]"),
    (
        "seq.collect",
        "seq.collect [[1z 2z] [3z 4z]]",
        "[[1 3] [1 4] [2 3] [2 4]]",
    ),
    (
        "seq.traverse",
        "seq.traverse &twice [1z 2z]",
        "[[1 2] [1 2] [1 2] [1 2]]",
    ),
];

const RESULT_CONSTRUCTORS: &[Case] = &[
    ("^0", "failed", "err missing"),
    ("^1", "ready", "ok 6"),
    ("res.bind", "res.bind &step ready", "ok 7"),
];

const COLLECTIONS: &[Case] = &[
    ("#", "# [1 2 3]", "3"),
    ("..", ".. 2 4", "[2 3 4]"),
    ("@", "@ (@ &+ 2z) 3z", "5"),
    ("@@", "@@ &+ (2z,3z)", "5"),
    ("@:", "@: &key [3z 4z]", "[1 0]"),
    ("?:", "?: [1b 0b] [4z 5z]", "[4]"),
    ("=:", ".: 1z (=: &key [3z 4z 5z])", "?1 [3 5]"),
    (">:", ">: &key [3z 4z 1z 2z]", "[4 2 3 1]"),
    ("<:", "<: &key [3z 4z 1z 2z]", "[3 1 4 2]"),
    ("+:", "+: [1z] [2z 3z]", "[1 2 3]"),
    ("*.", "*. [1z 2z] [\"a\" \"b\"]", "[(1, a) (2, b)]"),
    (
        "*:",
        "*: [1z 2z] [\"a\" \"b\"]",
        "[(1, a) (1, b) (2, a) (2, b)]",
    ),
    (
        "=.",
        "=. [(1z,\"a\") (2z,\"b\") (1z,\"a\")]",
        "[(1, a) (2, b)]",
    ),
    (".:", ".: 2n [4z 6z]", "?1 6"),
    ("[:", "[: 2n [4z 6z 9z]", "[4 6]"),
    ("/:", "/: &- 10z [1z 2z 3z]", "4"),
    ("\\:", "\\: &- 10z [1z 2z 3z]", "[10 9 7 4]"),
    ("[:", "[: 2n \"abc\"", "ab"),
    (":]", ":] 2n [1z 2z 3z]", "[3]"),
    ("sect", "sect 2n 2n [1z 2z 3z 4z]", "[2 3]"),
    ("rev", "rev \"a\\u{e9}c\"", "céa"),
    (",.", ",. [[1z 2z] [3z]]", "[1 2 3]"),
    ("|:", "|: [[1z 2z] [3z 4z]]", "[[1 3] [2 4]]"),
    ("@/", "@/ &- [10z 3z 2z]", "?1 5"),
];

const RECORDS: &[Case] = &[
    (
        "rec.merge",
        "rec.merge .{w := 1z} .{v := 2n}",
        "{w := 1; v := 2}",
    ),
    ("rec.drop", "rec.drop &.w entry", "{v := 4}"),
    ("rec.path", "rec.path &.v", "<lens>"),
    (
        "rec.then",
        "rec.get (rec.then (rec.path &.inr) (rec.path &.v)) .{ inr := entry }",
        "4",
    ),
    ("rec.get", "rec.get p entry", "4"),
    ("rec.set", ".v rec.set p 8z entry", "8"),
    ("rec.over", ".v rec.over p &next entry", "5"),
    ("rec.preview", "rec.preview p (?1 entry)", "?1 4"),
    (
        "rec.over_some",
        "rec.preview p (rec.over_some p &next (?1 entry))",
        "?1 5",
    ),
];

const REDUCTIONS: &[Case] = &[
    ("+/", "+/ [3z 4z]", "7"),
    ("*/", "*/ [3z 4z]", "12"),
    (">/", ">/ [3z 9z 4z]", "?1 9"),
    ("</", "</ [3z 9z 4z]", "?1 3"),
    ("avg", "avg [1q 2q]", "?1 3/2"),
    ("pct", "pct 25q [6q 0q]", "?1 3/2"),
    ("med", "med [1q 4q]", "?1 5/2"),
    ("sd", "sd [4q 4q]", "?1 0"),
    ("var", "var [1q 3q]", "?1 1"),
];

const CSV_CODECS: &[Case] = &[
    ("csv.decode", ".value decoded_rows", "[17/6]"),
    ("csv.encode", "== (csv.encode rows) wire", "1b"),
];

#[test]
fn pure_csv_codecs_execute_in_hir() {
    assert_cases_with(
        r#"<< "csv"

sample ::
    value : q
empty:#sample := #[]
decoded:#sample^csverr := csv.decode "value\n17/6\n"
decoded_rows := ^= decoded =>
    _ : empty
wire:s^csverr := ^1 "k,value\r\n1,2\r\n1,3\r\n"
"#,
        CSV_CODECS,
    );
}

const TABLES: &[Case] = &[
    ("#[", "# #[.{ x := 2z }]", "1"),
    ("#:", ".x #: .{ x := [2z 3z] }", "[2 3]"),
    (
        ":#",
        ":# rows",
        "[{k := 1; value := 2} {k := 1; value := 3}]",
    ),
    ("df.agg", ".count df.agg &.k &summ rows", "[2]"),
    ("df.structural", ".value df.structural rows", "[2 3]"),
    ("df.extend", ".b df.extend .{ b := [8z 9z] } rows", "[8 9]"),
];

const EFFECTS: &[&str] = &[
    "!",
    "io.print",
    "io.read",
    "io.write",
    "io.exists",
    "csv.read",
    "csv.write",
];

// Each name below is actually invoked in the strict public fixtures in
// tests/data/stdlib.rs. Prelude print, fs.exists and stat add aliases,
// not new canonical entries. Keep complete equality with the registry.
const STDLIB_05: &[&str] = &[
    "opt.map",
    "opt.bind",
    "opt.result",
    "res.map",
    "res.maperr",
    "res.collect",
    "res.partition",
    "res.ok",
    "res.optional",
    "io.readln",
    "fs.ls",
    "fs.mkdir",
    "fs.base",
    "fs.join",
    "sys.args",
    "sys.env",
    "sys.pid",
    "clock.now",
    "clock.monotonic",
    "str.upper",
    "str.lower",
    "str.trim",
    "str.split",
    "str.join",
    "str.graphemes",
    "str.grapheme_count",
    "str.nfc",
    "str.nfd",
    "str.nfkc",
    "str.nfkd",
    "rx.find",
    "dt.days",
    "dt.date",
    "json.encode",
    "json.decode",
];

// Each entry has a strict public fixture in tests/data/relations.rs.
const RELATIONAL_06: &[&str] = &[
    "*=",
    "*?",
    "df.semi",
    "df.anti",
    "df.union",
    "df.distinct",
    "df.select",
    "df.dropna",
    "df.fill",
    "df.present",
];

// Exercised through ordinary and strict HIR by tests/data/arrays.rs.
const ARRAYS_012: &[&str] = &[
    "arr.reshape",
    "arr.shape",
    "arr.ravel",
    "arr.at",
    "arr.map",
    "arr.zip",
    "arr.outer",
    "arr.rankmap",
    "arr.scan",
    "arr.windows",
    "arr.select",
    "arr.grade",
    "arr.permute",
];

const DENSE_ARRAYS: &[Case] = &[
    ("arr.get", "arr.get [2n 1n] m", "3"),
    ("form", "dim (form [2n] [1z 2z])", "[2]"),
    ("arr.axes", ",. (arr.axes [2n 1n] m)", "[1 3 2 4]"),
    ("arr.sect", ",. (arr.sect [2n 1n] [1n 2n] m)", "[3 4]"),
    ("arr.red", ",. (arr.red 2n &- m)", "[?1 -1 ?1 -1]"),
    ("arr.fold", ",. (arr.fold 1n &- 10z m)", "[6 4]"),
    ("arr.scana", ",. (arr.scana 1n &+ 0z m)", "[0 0 1 2 4 6]"),
    (
        "arr.dot",
        "arr.dot (form [2n] [1z 2z]) (form [2n] [3z 4z])",
        "11",
    ),
    ("arr.mul", ",. (arr.mul m m)", "[7 10 15 22]"),
    ("arr.diag", ",. (arr.diag m)", "[1 4]"),
    (
        "arr.rank2",
        ",. (arr.rank2 [1n 1n] &cellcount m m)",
        "[4 4]",
    ),
    (
        "arr.stack",
        ",. (arr.stack [2n] (arr.rank 1n &. m))",
        "[1 2 3 4]",
    ),
    ("arr.reds", ",. (arr.reds [2n] &- m)", "[?1 -1 ?1 -1]"),
    ("arr.folds", ",. (arr.folds [2n] &- 10z m)", "[7 3]"),
    (
        "arr.contract",
        ",. (arr.contract [2n] [1n] m m)",
        "[7 10 15 22]",
    ),
    ("arr.gather", ",. (?! arr.gather 1n [2n 1n] m)", "[3 4 1 2]"),
    (
        "arr.scatter",
        ",. (?! arr.scatter 1n [2n] (form [1n 2n] [9z 8z]) m)",
        "[1 2 9 8]",
    ),
    ("arr.window", "dim (arr.window [2n] [2n] m)", "[2 1 2]"),
    (
        "arr.conv",
        ",. (arr.conv [2n] (form [2n] [1z 2z]) m)",
        "[4 10]",
    ),
];

const MATHESIS: &[Case] = &[
    ("math.floor", "math.floor -1.25q", "-2"),
    ("math.ceil", "math.ceil -1.25q", "-1"),
    ("math.trunc", "math.trunc -1.25q", "-1"),
    ("math.round", "math.round 2.5q", "2"),
    ("math.sign", "math.sign -3z", "-1"),
    ("math.frac", "math.frac -1.25q", "-1/4"),
    ("math.recip", "math.recip 8z", "1/8"),
    ("math.exp", "math.exp 0r", "1"),
    ("math.expm1", "math.expm1 0r", "0"),
    ("math.ln", "math.ln 1r", "0"),
    ("math.log10", "math.log10 1r", "0"),
    ("math.log1p", "math.log1p 0r", "0"),
    ("math.sin", "math.sin 0r", "0"),
    ("math.cos", "math.cos 0r", "1"),
    ("math.tan", "math.tan 0r", "0"),
    ("math.asin", "math.asin 0r", "0"),
    ("math.acos", "math.acos 1r", "0"),
    ("math.atan", "math.atan 0r", "0"),
    ("math.sinh", "math.sinh 0r", "0"),
    ("math.cosh", "math.cosh 0r", "1"),
    ("math.tanh", "math.tanh 0r", "0"),
    ("math.asinh", "math.asinh 0r", "0"),
    ("math.acosh", "math.acosh 1r", "0"),
    ("math.atanh", "math.atanh 0r", "0"),
    ("math.rad", "math.rad 0r", "0"),
    ("math.deg", "math.deg 0r", "0"),
    ("math.gamma", "math.gamma 1r", "1"),
    ("math.lgamma", "math.lgamma 1r", "0"),
    ("math.erf", "math.erf 0r", "0"),
    ("math.erfc", "math.erfc 0r", "1"),
    ("math.log", "math.log 2r 1r", "0"),
    ("math.pow", "math.pow 2r 3r", "8"),
    ("math.root", "math.root 1n 6r", "6"),
    ("math.hypot", "math.hypot 3r 4r", "5"),
    ("math.atan2", "math.atan2 0r 1r", "0"),
    ("math.beta", "math.beta 1r 1r", "1"),
    ("math.pi", "math.pi", "3.141592653589793"),
    ("math.e", "math.e", "2.718281828459045"),
    ("math.tau", "math.tau", "6.283185307179586"),
    ("math.gcd", "math.gcd 6z 4z", "2"),
    ("math.lcm", "math.lcm 6z 4z", "12"),
    ("math.fact", "math.fact 5n", "120"),
    ("math.choose", "math.choose 5n 3n", "10"),
    ("math.perm", "math.perm 5n 3n", "60"),
    ("math.modpow", "math.modpow 3n 5n 7n", "5"),
    ("math.isqrt", "math.isqrt 80n", "8"),
    ("math.prime", "math.prime 97n", "1b"),
    ("math.factor", "math.factor 12n", "[2 2 3]"),
    ("math.divisors", "math.divisors 12n", "[1 2 3 4 6 12]"),
    ("math.fib", "math.fib 10n", "55"),
    ("poly.eval", "poly.eval [1z 2z] 2z", "5"),
    ("poly.add", "poly.add [1z 2z] [3z 4z]", "[4 6]"),
    ("poly.sub", "poly.sub [2z 4z] [1z 4z]", "[1]"),
    ("poly.mul", "poly.mul [1z 2z] [3z 4z]", "[3 10 8]"),
    ("poly.deriv", "poly.deriv [1z 2z 3z]", "[2 6]"),
    ("poly.integ", "poly.integ [1q 2q]", "[0 1 1]"),
    ("poly.degree", "poly.degree [1z 2z 0z]", "?1 1"),
    ("num.bisect", "num.bisect &line 0r 2r opts", "ok 1"),
    ("num.newton", "num.newton &line &one 1r opts", "ok 1"),
    ("num.integrate", "num.integrate &one 0r 1r opts", "ok 1"),
    ("num.interp", "num.interp [0r 1r] [0r 1r] 0.5r", "ok 0.5"),
    ("num.diff", "num.diff &line 3r 0.125r", "ok 1"),
];

const ALGEBRA: &[Case] = &[
    ("lin.eye", "lin.eye 2n", "array [2 2] [1 0 0 1]"),
    (
        "lin.diag",
        "lin.diag (form [2] [1.20d 2.30d])",
        "ok array [2 2] [1.20 0 0 2.30]",
    ),
    ("lin.trace", "lin.trace natural", "ok 1"),
    ("lin.norm", "lin.norm (form [2] [3r 4r])", "ok 5"),
    ("lin.frob", "lin.frob (form [2 2] [0r 3r 4r 0r])", "ok 5"),
    ("lin.det", "lin.det natural", "ok -2"),
    ("lin.rank", "@ &lin.rank (form [2 2] [1z 2z 2z 4z])", "ok 1"),
    (
        "lin.solve",
        "lin.solve natural (form [2] [2n 3n])",
        "ok array [2] [2 1]",
    ),
    (
        "lin.inv",
        "lin.inv (form [2 2] [2z 0z 0z 4z])",
        "ok array [2 2] [1/2 0 0 1/4]",
    ),
    (
        "lin.pow",
        "lin.pow (form [2 2] [1z 1z 0z 1z]) 3n",
        "ok array [2 2] [1 3 0 1]",
    ),
    (
        "lin.lu",
        "lin.lu matrix",
        "ok {p := [2 1]; l := array [2 2] [1 0 0 1]; u := array [2 2] [1 1 0 2]}",
    ),
    (
        "lin.qr",
        "@ qr matrix_id",
        "ok {q := array [2 2] [-1 0 0 -1]; r := array [2 2] [-1 0 0 -1]}",
    ),
    (
        "lin.cholesky",
        "lin.cholesky (form [2 2] [4r 2r 2r 2r])",
        "ok array [2 2] [2 0 1 1]",
    ),
    (
        "lin.lstsq",
        "lin.lstsq 1e-12r (form [3 2] [1r 0r 0r 1r 0r 0r]) (form [3] [2r 3r 4r])",
        "ok array [2] [2 3]",
    ),
    (
        "lin.eigvalsh",
        "lin.eigvalsh (form [2 2] [1r 0r 0r 2r])",
        "ok array [2] [1 2]",
    ),
    (
        "lin.eigh",
        "lin.eigh (form [2 2] [1r 0r 0r 2r])",
        "ok {values := array [2] [1 2]; vectors := array [2 2] [1 0 0 1]}",
    ),
    (
        "lin.eigvalsh_range",
        "lin.eigvalsh_range 2n 2n (form [2 2] [1r 0r 0r 2r])",
        "ok array [1] [2]",
    ),
    (
        "lin.eigh_range",
        "lin.eigh_range 2n 2n (form [2 2] [1r 0r 0r 2r])",
        "ok {values := array [1] [2]; vectors := array [2 1] [0 1]}",
    ),
    (
        "lin.eigsh_apply",
        "lin.eigsh_apply 1n 1n &. .{ basis := 1n, max_restarts := 0n, tolerance := 1e-12r }",
        "ok {values := array [1] [1]; vectors := array [1 1] [1]; residuals := array [1] [0]; iterations := 2}",
    ),
    (
        "lin.lu_solver",
        "(^ =>\n    solve := ^? lin.lu_solver matrix_id\n    ,. (^? @ solve (form [2n] [2r 3r]))\n)",
        "ok [2 3]",
    ),
    (
        "lin.qr_solver",
        "(^ =>\n    solve := ^? lin.qr_solver 1e-12r matrix_id\n    ,. (^? @ solve (form [2n] [2r 3r]))\n)",
        "ok [2 3]",
    ),
    (
        "lin.cholesky_solver",
        "(^ =>\n    solve := ^? lin.cholesky_solver matrix_id\n    ,. (^? @ solve (form [2n] [2r 3r]))\n)",
        "ok [2 3]",
    ),
    ("cx.make", "cx.make 3r 4r", "cx(3, 4)"),
    ("cx.re", "cx.re a", "3"),
    ("cx.im", "cx.im a", "4"),
    ("cx.conj", "@ conj a", "cx(3, -4)"),
    ("cx.abs", "cx.abs a", "5"),
    ("cx.arg", "cx.arg (cx.make 1r 0r)", "0"),
    ("cx.sqrt", "cx.sqrt (cx.make 3r 4r)", "cx(2, 1)"),
    ("cx.root", "cx.root 2n (cx.make 3r 4r)", "cx(2, 1)"),
    ("cx.polar", "cx.polar 2r 0r", "cx(2, 0)"),
    ("cx.exp", "cx.exp (cx.make 0r 0r)", "cx(1, 0)"),
    ("cx.ln", "cx.ln (cx.make 1r 0r)", "cx(0, 0)"),
    (
        "cx.dot",
        "cx.dot (form [1n] [a]) (form [1n] [b])",
        "ok cx(-2, 11)",
    ),
    (
        "cx.mul",
        "cx.mul (form [1n 2n] [a b]) (form [2n 1n] [a b])",
        "ok array [1 1] [cx(-4, 20)]",
    ),
    (
        "cx.adjoint",
        "cx.adjoint (form [1n 2n] [b (cx.make 1r 0r)])",
        "ok array [2 1] [cx(-2, -1) cx(1, -0)]",
    ),
];

const STATISTICA: &[Case] = &[
    ("stat.median", "stat.median xs", "?1 2"),
    ("stat.var", "stat.var [0q 2q]", "?1 1"),
    ("stat.vars", "stat.vars [0q 2q]", "?1 2"),
    ("stat.mad", "stat.mad xs", "?1 1"),
    ("stat.iqr", "stat.iqr xs", "?1 1"),
    ("stat.sds", "stat.sds [0q 0q]", "?1 0"),
    ("stat.skew", "stat.skew xs", "?1 0"),
    ("stat.kurt", "stat.kurt [0q 2q]", "?1 -2"),
    ("stat.mode", "stat.mode [1z 1z 2z]", "[1]"),
    ("stat.cummin", "stat.cummin [3z 2z 4z]", "[3 2 2]"),
    ("stat.cummax", "stat.cummax [3z 2z 4z]", "[3 3 4]"),
    ("stat.rank", "stat.rank [2z 1z 2z]", "[5/2 1 5/2]"),
    ("stat.cumsum", "stat.cumsum xs", "[1 3 6]"),
    ("stat.cummean", "stat.cummean xs", "[1 3/2 2]"),
    ("stat.cumvar", "stat.cumvar xs", "[0 1/4 2/3]"),
    ("stat.center", "stat.center xs", "[-1 0 1]"),
    ("stat.scale", "stat.scale [0q 2q]", "?1 [0 2]"),
    ("stat.standardize", "stat.standardize [0q 2q]", "?1 [-1 1]"),
    ("stat.normalize", "stat.normalize xs", "?1 [0 1/2 1]"),
    ("stat.freq", "stat.freq [1z 1z 2z]", "[(1, 2) (2, 1)]"),
    ("stat.mean", "stat.mean xs", "?1 2"),
    (
        "stat.describe",
        "stat.describe [0q 2q]",
        "{count := 2; mean := ?1 1; variance := ?1 1; sd := ?1 1; min := ?1 0; max := ?1 2; q1 := ?1 1/2; median := ?1 1; q3 := ?1 3/2}",
    ),
    ("stat.sd", "stat.sd [0q 2q]", "?1 1"),
    ("stat.quantile", "stat.quantile (/ 1q 4q) xs", "?1 3/2"),
    ("stat.percentile", "stat.percentile 25q xs", "?1 3/2"),
    ("stat.cov", "stat.cov [0q 2q] [1q 3q]", "?1 1"),
    ("stat.covs", "stat.covs [0q 2q] [1q 3q]", "?1 2"),
    ("stat.cor", "stat.cor xs xs", "?1 1"),
    ("stat.spearman", "stat.spearman xs [3q 2q 1q]", "?1 -1"),
    ("stat.wmean", "stat.wmean [1q 0q 1q] xs", "?1 2"),
    ("stat.wvar", "stat.wvar [1q 0q 1q] xs", "?1 1"),
    (
        "stat.wquantile",
        "stat.wquantile (/ 1q 2q) [1q 0q 1q] xs",
        "?1 1",
    ),
    (
        "stat.histogram",
        "stat.histogram 2n [0q 1q 2q]",
        "[(0, 1, 1) (1, 2, 2)]",
    ),
    ("stat.rollsum", "stat.rollsum 2n xs", "[3 5]"),
    ("stat.rollmean", "stat.rollmean 2n xs", "[3/2 5/2]"),
    ("stat.rollvar", "stat.rollvar 2n xs", "[1/4 1/4]"),
    ("stat.rollmin", "stat.rollmin 2n xs", "[1 2]"),
    ("stat.rollmax", "stat.rollmax 2n xs", "[2 3]"),
    ("stat.rollcor", "stat.rollcor 2n xs xs", "[?1 1 ?1 1]"),
    ("stat.lag", "stat.lag 1n xs", "[?0 ?1 1 ?1 2]"),
    ("stat.lead", "stat.lead 1n xs", "[?1 2 ?1 3 ?0]"),
    ("stat.diff", "stat.diff 1n xs", "[1 1]"),
    ("stat.autocov", "stat.autocov 0n xs", "?1 2/3"),
    ("stat.autocor", "stat.autocor 0n xs", "?1 1"),
    ("stat.ewma", "stat.ewma (/ 1q 2q) xs", "[1 3/2 9/4]"),
    (
        "dist.normal",
        "(^ =>\n    d0 := ^? dist.normal 0r 1r\n    ()\n)",
        "ok ()",
    ),
    (
        "dist.uniform",
        "(^ =>\n    d0 := ^? dist.uniform 0r 2r\n    ()\n)",
        "ok ()",
    ),
    (
        "dist.duniform",
        "(^ =>\n    d0 := ^? dist.duniform 0z 1z\n    ()\n)",
        "ok ()",
    ),
    (
        "dist.exponential",
        "(^ =>\n    d0 := ^? dist.exponential 1r\n    ()\n)",
        "ok ()",
    ),
    ("dist.gamma", "(^ =>\n    d0 := ^? dist.gamma 2r 1r\n    ()\n)", "ok ()"),
    ("dist.beta", "(^ =>\n    d0 := ^? dist.beta 2r 2r\n    ()\n)", "ok ()"),
    ("dist.t", "(^ =>\n    d0 := ^? dist.t 5r\n    ()\n)", "ok ()"),
    ("dist.chisq", "(^ =>\n    d0 := ^? dist.chisq 4r\n    ()\n)", "ok ()"),
    ("dist.f", "(^ =>\n    d0 := ^? dist.f 3r 4r\n    ()\n)", "ok ()"),
    (
        "dist.bernoulli",
        "(^ =>\n    d0 := ^? dist.bernoulli 0.5r\n    ()\n)",
        "ok ()",
    ),
    (
        "dist.binomial",
        "(^ =>\n    d0 := ^? dist.binomial 4n 0.5r\n    ()\n)",
        "ok ()",
    ),
    ("dist.poisson", "(^ =>\n    d0 := ^? dist.poisson 1r\n    ()\n)", "ok ()"),
    (
        "dist.geometric",
        "(^ =>\n    d0 := ^? dist.geometric 0.5r\n    ()\n)",
        "ok ()",
    ),
    (
        "dist.pdf",
        "(^ =>\n    d0 := ^? dist.uniform 0r 2r\n    ^? dist.pdf d0 0.5r\n)",
        "ok 0.5",
    ),
    (
        "dist.cdf",
        "(^ =>\n    d0 := ^? dist.uniform 0r 2r\n    ^? dist.cdf d0 1r\n)",
        "ok 0.5",
    ),
    (
        "dist.sf",
        "(^ =>\n    d0 := ^? dist.uniform 0r 2r\n    ^? dist.sf d0 1r\n)",
        "ok 0.5",
    ),
    (
        "dist.quantile",
        "(^ =>\n    d0 := ^? dist.uniform 0r 2r\n    ^? dist.quantile d0 0.5r\n)",
        "ok 1",
    ),
    (
        "dist.mean",
        "(^ =>\n    d0 := ^? dist.uniform 0r 2r\n    ^? dist.mean d0\n)",
        "ok 1",
    ),
    (
        "dist.var",
        "(^ =>\n    d0 := ^? dist.uniform 0r 2r\n    < (| (- (^? dist.var d0) (/ 1r 3r))) 1e-15r\n)",
        "ok 1b",
    ),
    ("rng.seed", "(^ =>\n    s0 := ^? rng.seed 0n\n    ()\n)", "ok ()"),
    (
        "rng.derive",
        "(^ =>\n    s0 := ^? rng.derive seed0 7n\n    ()\n)",
        "ok ()",
    ),
    ("rng.uint", "(^ =>\n    .1 (^? rng.uint seed0 1n)\n)", "ok 1"),
    ("rng.real", ">= .1 (rng.real seed0) 0r", "1b"),
    ("rng.perm", "(^ =>\n    # .1 (^? rng.perm seed0 3n)\n)", "ok 3"),
    (
        "rng.indices",
        "(^ =>\n    # .1 (^? rng.indices seed0 5n 4n 1b)\n)",
        "ok 4",
    ),
    (
        "rng.bootstrap",
        "(^ =>\n    # .1 (^? rng.bootstrap seed0 5n 3n 2n)\n)",
        "ok 2",
    ),
    (
        "rng.sample",
        "(^ =>\n    .1 (^? rng.sample seed0 (^? dist.bernoulli 1r))\n)",
        "ok 1",
    ),
    (
        "rng.samples",
        "(^ =>\n    ,. .1 (^? rng.samples seed0 (^? dist.bernoulli 1r) [1n 2n])\n)",
        "ok [1 1]",
    ),
    (
        "rng.shuffle",
        "(^ =>\n    # .1 (^? rng.shuffle seed0 [\"a\" \"b\"])\n)",
        "ok 2",
    ),
    (
        "rng.pick",
        "(^ =>\n    # .1 (^? rng.pick seed0 1n 0b [\"a\" \"b\"])\n)",
        "ok 1",
    ),
    (
        "reg.ols",
        "(^ =>\n    fit0 := ^? reg.ols mx ys 1e-8r\n    .rank fit0\n)",
        "ok 2",
    ),
    (
        "reg.olswith",
        "(^ =>\n    fit0 := ^? reg.olswith 1e-8r mx ys\n    .rank fit0\n)",
        "ok 2",
    ),
    (
        "reg.wls",
        "(^ =>\n    fit0 := ^? reg.wls mx ys ws 1e-8r\n    .rank fit0\n)",
        "ok 2",
    ),
    (
        "reg.simple",
        "(^ =>\n    fit0 := ^? reg.simple ys ys 1e-8r\n    .rank fit0\n)",
        "ok 2",
    ),
    (
        "reg.multiple",
        "(^ =>\n    fit0 := ^? reg.multiple mx ys 1e-8r\n    .rank fit0\n)",
        "ok 2",
    ),
    ("infer.meanci", "infer.meanci [2r 2r 2r] 0.95r", "ok (2, 2)"),
    (
        "infer.meanciwith",
        "infer.meanciwith 0.95r [2r 2r 2r]",
        "ok (2, 2)",
    ),
    (
        "infer.ttest",
        "infer.ttest [1r 2r 3r] 2r 0z",
        "ok {stat := 0; p := 1; df := 2}",
    ),
    (
        "infer.welch",
        "(^ =>\n    test0 := ^? infer.welch [1r 2r 3r] [1r 2r 3r] 0z\n    .p test0\n)",
        "ok 1",
    ),
    (
        "infer.paired",
        "infer.paired [0r 2r 4r] [1r 2r 3r] 0z",
        "ok {stat := 0; p := 1; df := 2}",
    ),
    (
        "infer.chisq",
        "infer.chisq [1r 2r] [1r 2r]",
        "ok {stat := 0; p := 1; df := 1}",
    ),
    (
        "infer.corr",
        "(^ =>\n    test0 := ^? infer.corr [1r 2r 3r 4r] [1r 2r 2r 1r] 0z\n    < (| .stat test0) 1e-15r\n)",
        "ok 1b",
    ),
    (
        "infer.bootstrap",
        "(^ =>\n    out := ^? infer.bootstrap seed0 8n 0.9r &constant [1r 2r 3r]\n    .1 out\n)",
        "ok (2, 2)",
    ),
];

const TABULA_JOINS: &[Case] = &[
    (
        "df.right",
        ".1 (:# (df.right &.k &.k rows samples))",
        "[?1 {k := 1; value := 2} ?1 {k := 1; value := 3} ?0]",
    ),
    ("df.full", "# (df.full &.k &.k samples rows)", "3"),
    ("df.cross", "# (df.cross rows samples)", "4"),
    (
        "df.asof",
        ".2 (:# (df.asof &.k &.k -1z (?1 1z) samples rows))",
        "[?1 {k := 1; value := 3} ?1 {k := 1; value := 3}]",
    ),
];

const TABULA_QUERY: &[Case] = &[
    (
        "query.from",
        ".value (query.run (query.from samples))",
        "[9 8]",
    ),
    (
        "query.select",
        ".value (query.run (query.select &copy ql))",
        "[2 3]",
    ),
    (
        "query.filter",
        ".value (query.run (query.filter &after_two ql))",
        "[3]",
    ),
    (
        "query.sort",
        ".value (query.run (query.sort &.value 1b ql))",
        "[3 2]",
    ),
    (
        "query.limit",
        ".value (query.run (query.limit 1n ql))",
        "[2]",
    ),
    (
        "query.distinct",
        "# (query.run (query.distinct (query.from (+: rows rows))))",
        "2",
    ),
    ("query.run", "# (query.run ql)", "2"),
    (
        "query.explain",
        "query.explain (query.limit 1n ql)",
        "Limit <- Source",
    ),
    (
        "query.join",
        "# (query.run (query.join &.k &.k ql qr))",
        "2",
    ),
    (
        "query.left",
        "# (query.run (query.left &.k &.k qr ql))",
        "3",
    ),
    (
        "query.semi",
        ".value (query.run (query.semi &.k &.k qr ql))",
        "[9]",
    ),
    (
        "query.anti",
        ".value (query.run (query.anti &.k &.k qr ql))",
        "[8]",
    ),
    (
        "query.aggregate",
        ".count (query.run (query.aggregate &.k &summ ql))",
        "[2]",
    ),
    (
        "query.profile",
        ".rows (query.profile (query.limit 1n ql))",
        "1",
    ),
    (
        "query.window",
        ".2 (query.run (query.window &ordinal ql))",
        "[1 2]",
    ),
    (
        "query.reshape",
        ".value (query.run (query.reshape &tail ql))",
        "[3]",
    ),
];

const FLUXUS: &[Case] = &[
    (
        "stream.from",
        "stream.collect (stream.from [5n 7n])",
        "[5 7]",
    ),
    (
        "stream.range",
        "stream.collect (stream.range 2n 3n)",
        "[2 3 4]",
    ),
    (
        "stream.unfold",
        "stream.collect (stream.unfold 0n &advance)",
        "[0 1 2]",
    ),
    (
        "stream.map",
        "stream.collect (stream.map &addone xs)",
        "[2 3 4]",
    ),
    (
        "stream.filter",
        "stream.collect (stream.filter &past xs)",
        "[2 3]",
    ),
    ("stream.take", "stream.collect (stream.take 2n xs)", "[1 2]"),
    (
        "stream.iterate",
        "stream.collect (stream.take 3n (stream.iterate &addone 5n))",
        "[5 6 7]",
    ),
    (
        "stream.repeat",
        "stream.collect (stream.take 2n (stream.repeat 5n))",
        "[5 5]",
    ),
    ("stream.drop", "stream.collect (stream.drop 1n xs)", "[2 3]"),
    (
        "stream.takewhile",
        "stream.collect (stream.takewhile &past (stream.drop 1n xs))",
        "[2 3]",
    ),
    (
        "stream.scan",
        "stream.collect (stream.scan &+ 4n xs)",
        "[4 5 7 10]",
    ),
    (
        "stream.zip",
        "stream.collect (stream.zip xs (stream.range 5n 2n))",
        "[(1, 5) (2, 6)]",
    ),
    (
        "stream.concat",
        "stream.collect (stream.concat xs (stream.range 5n 2n))",
        "[1 2 3 5 6]",
    ),
    (
        "stream.interleave",
        "stream.collect (stream.interleave xs (stream.range 5n 2n))",
        "[1 5 2 6 3]",
    ),
    (
        "stream.batch",
        "stream.collect (stream.batch 2n xs)",
        "[[1 2] [3]]",
    ),
    (
        "stream.window",
        "stream.collect (stream.window 2n xs)",
        "[[1 2] [2 3]]",
    ),
    ("stream.fold", "stream.fold 4n &+ xs", "10"),
    ("stream.foldwith", "stream.foldwith &+ 4n xs", "10"),
    ("stream.collect", "stream.collect xs", "[1 2 3]"),
];

#[test]
fn all_registered_fluxus_builtins_execute_in_hir() {
    assert_cases_with(
        r#"
<< "stream"
advance(x:n):?(n,n) := ? (< x 3n) (?1 (x,+ x 1n)) ?0
addone(x:n):n := + 1n x
past(x:n):b := > x 1n
xs := stream.range 1n 3n
"#,
        FLUXUS,
    );
}

const TABULA_GROUPS: &[Case] = &[
    ("df.countby", ".value (df.countby &.p t)", "[2 1]"),
    (
        "df.ndistinctby",
        ".value (df.ndistinctby &.p &.flag t)",
        "[2 1]",
    ),
    ("df.sumby", ".value (df.sumby &.p &.x t)", "[8 4]"),
    ("df.prodby", ".value (df.prodby &.p &.x t)", "[12 4]"),
    ("df.meanby", ".value (df.meanby &.p &.x t)", "[?1 4 ?1 4]"),
    (
        "df.medianby",
        ".value (df.medianby &.p &.x t)",
        "[?1 4 ?1 4]",
    ),
    (
        "df.quantileby",
        ".value (df.quantileby 0.25q &.p &.x t)",
        "[?1 3 ?1 4]",
    ),
    ("df.varby", ".value (df.varby &.p &.x t)", "[?1 4 ?1 0]"),
    ("df.sdby", ".value (df.sdby &.p &.x t)", "[?1 2 ?1 0]"),
    ("df.minby", ".value (df.minby &.p &.x t)", "[2 4]"),
    ("df.maxby", ".value (df.maxby &.p &.x t)", "[6 4]"),
    ("df.firstby", ".value (df.firstby &.p &.x t)", "[2 4]"),
    ("df.lastby", ".value (df.lastby &.p &.x t)", "[6 4]"),
    ("df.allby", ".value (df.allby &.p &.flag t)", "[0b 0b]"),
    ("df.anyby", ".value (df.anyby &.p &.flag t)", "[1b 0b]"),
    ("df.covby", ".value (df.covby &.p &.x &.y t)", "[?1 8 ?1 0]"),
    ("df.corby", ".value (df.corby &.p &.x &.y t)", "[?1 1 ?0]"),
];

const TABULA_WINDOWS_AND_METADATA: &[Case] = &[
    ("df.rownum", "df.rownum &.p &.i t", "[2 1 1]"),
    ("df.rank", "df.rank &.p &.i t", "[2 1 1]"),
    ("df.denserank", "df.denserank &.p &.i t", "[2 1 1]"),
    ("df.lag", "df.lag 1n &.p &.i &.x t", "[?1 6 ?0 ?0]"),
    ("df.lead", "df.lead 1n &.p &.i &.x t", "[?0 ?0 ?1 2]"),
    ("df.cumsum", "df.cumsum &.p &.i &.x t", "[8 4 6]"),
    (
        "df.rollmean",
        "df.rollmean 2n &.p &.i &.x t",
        "[?1 4 ?0 ?0]",
    ),
    ("df.explode", ".2 (:# (df.explode &.2 nested))", "[1 2 3]"),
    ("df.unpivot", ".3 (:# (df.unpivot &pairs nested))", "[2 1]"),
    (
        "df.pivot",
        ".cells (df.pivot &.1 &.2 &.3 wide)",
        "[#{left : 7; right : 8} #{left : 9}]",
    ),
    ("df.schema", "df.schema meta", "[(id, n) (x, ?q)]"),
    ("df.describe", ".mean (df.describe meta)", "[?1 3/2 ?1 2]"),
];

// Pair the canonical spellings so the coverage assertion and concrete file
// round-trips enumerate the same operations, not an independent allow-list.
const TABULA_EXCHANGE: &[(&str, &str, &[u8])] = &[
    ("arrow.read", "arrow.write", b"ARROW1"),
    ("parquet.read", "parquet.write", b"PAR1"),
];

const TABULA_SAMPLES: &str = r#"
samples:#rs := #[rs { k := 1z, value := 9z } rs { k := 2z, value := 8z }]
"#;
const TABULA_COLUMNS: &str = r#"
t := #: .{ p := ["a" "b" "a"], i := [2n 3n 1n], x := [2q 4q 6q],
          y := [4q 5q 12q], flag := [1b 0b 0b] }
"#;

#[test]
fn all_registered_statistica_builtins_execute_in_hir() {
    assert_cases_with(
        r#"
<< "stat"
<< "dist"
<< "rng"
<< "reg"
<< "infer"
xs:[q] := [1q 2q 3q]
mx := form [3n 2n] [1r 0r 1r 1r 1r 2r]
ys := form [3n] [1r 2r 3r]
ws := form [3n] [1r 1r 1r]
no_seed:?rngstate := ?0
seed0:rngstate := (^= rng.seed 12n =>
    _ : ?! no_seed
)
constant(sample:[r]):r := 2r
"#,
        STATISTICA,
    );
}

fn expression_source(definitions: &str, expression: &str) -> String {
    let expression = expression.replace('\n', "\n    ");
    format!("{PRELUDE}\n{definitions}\n! =>\n    value := {expression}\n    (^= ! io.print value =>\n        _ : ()\n    )")
}

fn assert_cases(cases: &[Case]) {
    assert_cases_with("", cases);
}

fn assert_cases_with(definitions: &str, cases: &[Case]) {
    let mut failures = Vec::new();
    for &(op, expression, expected) in cases {
        let f = script(
            "builtin-coverage",
            &expression_source(definitions, expression),
        );
        let output = run_script(&f, &["run-hir"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() || stdout != format!("{expected}\n") {
            failures.push(format!(
                "{op}: {expression}: expected {expected:?}, got {stdout:?}; {stderr}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_runtime_registry_entry_has_a_strict_fixture() {
    let covered: BTreeSet<_> = [
        ARITHMETIC,
        LOGIC,
        RESULT_CONSTRUCTORS,
        ACTION_CONTEXTS,
        PURE_CONTEXTS,
        CANONICAL_SYMBOLIC,
        DERIVED_SCANS,
        COLLECTIONS,
        REDUCTIONS,
        RECORDS,
        TABLES,
        CSV_CODECS,
        DENSE_ARRAYS,
        MATHESIS,
        ALGEBRA,
        STATISTICA,
        TABULA_JOINS,
        TABULA_QUERY,
        TABULA_GROUPS,
        TABULA_WINDOWS_AND_METADATA,
        FLUXUS,
    ]
    .into_iter()
    .flat_map(|cases| cases.iter().map(|case| case.0))
    // Multi-batch execution fixture in data/tabula_exchange.rs.
    .chain(["arrow.fold", "arrow.fold_until"])
    // Both internal contraction dispatches are exercised in language/contractio.rs.
    .chain(["\0contractio.contract", "\0contractio.pair-map"])
    // Counted products and entry staging run in language/comprehensio_v.rs;
    // ordered intrinsic axis summation runs in language/derivatio.rs.
    .chain([
        "\0comprehensio.zip-product",
        "\0comprehensio.cartesian-product",
        "\0comprehensio.entries",
        "\0derivatio.sum-axes",
        "\0shape.bind-vector",
    ])
    // Internal checked dispatch for =.[.id] in language/clavis.rs (table and sequence).
    .chain(["df.distinctby", "\0derivatio.sum-axes"])
    .chain(
        EFFECTS
            .iter()
            .chain(STDLIB_05)
            .chain(RELATIONAL_06)
            .chain(ARRAYS_012)
            .copied(),
    )
    .chain(
        TABULA_EXCHANGE
            .iter()
            .flat_map(|(read, write, _)| [*read, *write]),
    )
    .collect();
    let registered: BTreeSet<_> = REGISTRY
        .iter()
        .filter(|entry| entry.availability == Availability::Runtime)
        .map(|entry| entry.canonical)
        .collect();
    assert_eq!(covered, registered);
}

#[test]
fn canonical_symbolic_builtins_execute_in_hir() {
    // Newly registered compounds intentionally have different historical boundaries.
    for &(op, expr, expected) in CANONICAL_SYMBOLIC.iter().chain(DERIVED_SCANS) {
        let f = script(
            "builtin-canonical-symbolic",
            &format!("<< \"arr\"\n\ndiff/2 => -\n!^ =>\n    ! print ({expr})\n"),
        );
        let output = canonical_flux()
            .current_dir(f.path())
            .args(["run-hir", "test.flx"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{op}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("{expected}\n")
        );
    }
}

#[test]
fn all_arithmetic_and_conversion_builtins_execute_in_hir() {
    assert_cases(ARITHMETIC);
}

#[test]
fn all_logic_and_optional_builtins_execute_in_hir() {
    assert_cases(LOGIC);
}

#[test]
fn result_constructors_and_bind_execute_in_hir() {
    assert_cases_with(
        r#"<< "res"
ready:z^s := ^1 6z
failed:z^s := ^0 "missing"
step(x:z):z^s := ^1 (+ x 1z)
"#,
        RESULT_CONSTRUCTORS,
    );
}

const CONTEXT_DEFS: &str = r#"<< "act"
<< "opt"
<< "res"
<< "seq"
<< "actres"
<< "actopt"
inc(x:z):z := + x 1z
halve(x:z):z := // x 2z
twice(x:z):[z] := [x x]
plus_ten(x:z):!z := act.pure (+ x 10z)
result_plus_ten(x:z):!(z^s) := act.pure (^1 (+ x 10z))
optional_plus_ten(x:z):!(?z) := act.pure (?1 (+ x 10z))
maybe(x:z):?z := ?1 (inc x)
success(x:z):z^s := ^1 (inc x)
code(x:s):z := 23z
fallback(u:()):?z := ?1 9z
positive(x:z):b := > x 0z
empty_value(u:()):z := 9z
ready_fn:(z->z)^s := ^1 &inc
ready_arg:z^s := ^1 4z
nested_ready:(z^s)^s := ^1 ready_arg
failed_arg:z^s := ^0 "missing"
action_map:(z->z)->!z->!z := &@:
wrapped_res:actres[s,z] := actres.from_result ready_arg
wrapped_res_err:actres[s,z] := actres.from_result failed_arg
wrapped_res_fn:actres[s,z->z] := actres.from_result ready_fn
wrapped_res_next(x:z):actres[s,z] := actres.pure (+ x 10z)
recover_res(x:s):actres[n,z] := actres.pure 4z
unwrap_fixed(x:actres[s,z]):!(z^s) := actres.unwrap x
wrapped_opt:actopt[z] := actopt.pure 4z
wrapped_opt_absent:actopt[z] := actopt.from_optional ?0
wrapped_opt_fn:actopt[z->z] := actopt.pure &inc
wrapped_opt_next(x:z):actopt[z] := actopt.pure (+ x 10z)
recover_opt(u:()):actopt[z] := actopt.pure 4z
"#;

#[test]
fn pure_applicatives_and_traversals_execute_in_hir() {
    assert_cases_with(CONTEXT_DEFS, PURE_CONTEXTS);
}

#[test]
fn suspended_applicatives_and_traversals_execute_in_hir() {
    assert_cases_with(CONTEXT_DEFS, ACTION_CONTEXTS);
}

#[test]
fn registered_record_operations_execute_in_hir() {
    assert_cases_with(
        r#"<< "rec"
entry := .{ w := "keep", v := 4z }
p:lens[.{w:s,v:z},z] := rec.path &.v
next(x:z):z := + x 1z"#,
        RECORDS,
    );
}

#[test]
fn all_collection_builtins_execute_in_hir() {
    assert_cases(COLLECTIONS);
}

#[test]
fn all_dense_array_builtins_execute_in_hir() {
    assert_cases_with(
        "m := form [2n 2n] [1z 2z 3z 4z]\ncellcount(a,b:array[z]):n := + (# a) (# b)",
        DENSE_ARRAYS,
    );
}

#[test]
fn all_registered_mathesis_builtins_execute_in_hir() {
    assert_cases_with(
        r#"<< "poly"
<< "num"
line(x:r):r := - x 1r
one(x:r):r := 1r
opts := .{ tol:=1e-10r, max:=1024n }
"#,
        MATHESIS,
    );
}

#[test]
fn all_registered_algebra_builtins_execute_in_hir() {
    assert_cases_with(
        r#"<< "lin"
<< "cx"
natural:array[n] := form [2 2] [0 2 1 1]
matrix:array[r] := :r natural
matrix_id:array[r] := :r (lin.eye 2n)
qr:array[r]->.{r:array[r],q:array[r]}^linerr := &lin.qr
a:cx := cx.make 3r 4r
b:cx := cx.make -2r 1r
conj:cx->cx := (& =>
    cx.conj
)
"#,
        ALGEBRA,
    );
}

#[test]
fn all_numeric_and_order_reductions_execute_in_hir() {
    assert_cases(REDUCTIONS);
}

#[test]
fn all_table_builtins_execute_in_hir() {
    assert_cases(TABLES);
}

#[test]
fn all_registered_tabula_joins_execute_in_hir() {
    assert_cases_with(TABULA_SAMPLES, TABULA_JOINS);
}

#[test]
fn all_registered_deferred_query_operations_execute_in_hir() {
    assert_cases_with(
        &format!(
            r#"{TABULA_SAMPLES}
<< "query"
ql := query.from rows
qr := query.from samples
copy(x:rs) := .{{ value := .value x }}
after_two(x:rs):b := > .value x 2z
ordinal(t:#rs):[n] := df.rownum &.k &.value t
tail(t:#rs):#rs := :] 1n t
"#
        ),
        TABULA_QUERY,
    );
}

#[test]
fn all_registered_grouped_summaries_execute_in_hir() {
    assert_cases_with(TABULA_COLUMNS, TABULA_GROUPS);
}

#[test]
fn all_registered_window_reshape_and_metadata_operations_execute_in_hir() {
    assert_cases_with(
        &format!(
            r#"{TABULA_COLUMNS}
nested := #[ ("first",[1z 2z]) ("last",[3z]) ]
pairs(x:(s,[z])) := [("length",# (.2 x))]
wide := #[ (1n,"left",7z) (1n,"right",8z) (2n,"left",9z) ]
meta := #: .{{ id := [1n 2n], x := [?1 2q ?0] }}
"#
        ),
        TABULA_WINDOWS_AND_METADATA,
    );
}

#[test]
fn all_registered_binary_table_actions_execute_in_hir() {
    for &(read, write, magic) in TABULA_EXCHANGE {
        let module = read.split_once('.').expect("qualified binary action").0;
        let f = script(
            "builtin-tabula-exchange",
            &format!(
                r#"
<< "{module}"
row :: {{ k:n, name:?s }}
t:#row := #[row {{ k := 1n, name := ?0 }} row {{ k := 2n, name := ?1 "fern" }}]
!^ =>
    wrote := ! {write} "roundtrip.bin" t
    back:!(#row^dataerr) := {read} "roundtrip.bin"
    ! print wrote
    ! print (^ =>
        result:#row := ^? ! back
        == t result
    )
"#
            ),
        );
        let output = run_script(&f, &["check"]);
        assert!(output.status.success(), "{read}: {:?}", output);
        let path = f.join("roundtrip.bin");
        assert!(!path.exists(), "checking {write} touched the filesystem");
        let output = run_script(&f, &["run-hir"]);
        assert!(output.status.success(), "{read}: {:?}", output);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "ok ()\nok 1b\n",
            "{read}"
        );
        let bytes = fs::read(&path).expect("binary table output");
        assert!(
            bytes.starts_with(magic) && bytes.ends_with(magic),
            "{write}"
        );
    }
}

#[test]
fn operating_and_csv_actions_execute_truly_and_remain_fallible() {
    let source = r#"
<< "io"
<< "csv"
err ::
    | file ioerr
    | badcsv csverr
row :: { n:z, text:s }
t:#row := #[row { n := 2, text := "comma,here" }]
! =>
    (^ =>
        (^= ! io.write "test.txt" "test payload" =>
            e : ^: file e
        )
        flag := (^= ! io.exists "test.txt" =>
            e : ^: file e
        )
        text := (^= ! io.read "test.txt" =>
            e : ^: file e
        )
        (^= ! csv.write "test.csv" t =>
            e : ^: badcsv e
        )
        actual:#row := (^= ! csv.read "test.csv" =>
            e : ^: badcsv e
        )
        (^= ! io.print (flag, text, .text actual) =>
            e : ^: file e
        )
        ()
    )
"#;
    let f = script("builtin-coverage", source);
    let checked = run_script(&f, &["check"]);
    assert!(
        checked.status.success() && checked.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert!(!f.join("test.txt").exists());
    let out = run_script(&f, &["run-hir"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "(1b, test payload, [comma,here])\n"
    );
    assert_eq!(
        fs::read_to_string(f.join("test.txt")).unwrap(),
        "test payload"
    );
    assert_eq!(
        fs::read_to_string(f.join("test.csv"))
            .unwrap()
            .replace("\r\n", "\n"),
        "n,text\n2,\"comma,here\"\n"
    );
}

#[test]
fn inherited_runtime_semantics_cover_empty_and_indirect_boundaries() {
    let fixture = r#"
<< "io"
sum(f,seed,xs) := /: f seed xs
minus(x:z,y:z):z := - x y
xs:[z] := []
bs:[b] := []
grid:[[z]] := []
! =>
    (^= ! io.print (sum &minus 8z [1z 2z],sum &minus 8z xs,\: &minus 8z xs) =>
        _ : ()
    )
    (^= ! io.print (&&/ bs,||/ bs,>/ xs,</ xs,|: grid,var xs,pct 50z xs) =>
        _ : ()
    )
    (^= ! io.print (.: 2n [1z 2z 3z]) =>
        _ : ()
    )
"#;
    let f = script("builtin-coverage", fixture);
    let out = run_script(&f, &["run-hir"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "(5, 8, [8])\n(1b, 0b, ?0, ?0, [], ?0, ?0)\n?1 2\n"
    );
}

#[test]
fn invalid_collection_shapes_have_typed_runtime_diagnostics() {
    for (source, message) in [
        ("*. [1z] [2z 3z]", "length"),
        ("|: [[1z] [2z 3z]]", "rectangular"),
        ("sect 0n 1n [2z]", "one-based"),
        ("pct 101z [1z 2z]", "percentile"),
    ] {
        let f = script("builtin-coverage", &expression_source("", source));
        let check = run_script(&f, &["check"]);
        assert!(
            check.status.success(),
            "{source}: {}",
            String::from_utf8_lossy(&check.stderr)
        );
        let run = run_script(&f, &["run-hir"]);
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(
            !run.status.success() && !stderr.contains("E0400") && stderr.contains(message),
            "{source}: {stderr}"
        );
    }
}

#[test]
fn exported_module_aliases_use_the_same_typed_operations() {
    let source = r#"
<< "io" : out
<< "statistics" : stat
<< "df" : tbl
row :: { k:z }
t:#row := #[row { k := 2z }]
summ(k:z,g:#row) := .{ k := k, size := # g }
emit:s->!(()^ioerr) := &out.println
!^ =>
    ! out.println (stat.mean [2q 4q],stat.pct 25q [0q 6q], .size tbl.agg &.k &summ t)
    ! @ emit "first-class alias"
"#;
    let f = script("builtin-coverage", source);
    let checked = run_script(&f, &["check"]);
    assert!(checked.status.success(), "{checked:?}");
    assert!(checked.stdout.is_empty());
    for mode in [&[][..], &["run-hir"][..]] {
        let out = run_script(&f, mode);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "(?1 3, ?1 3/2, [1])\nfirst-class alias\n"
        );
    }
}

#[test]
fn recognized_unsupported_operations_do_not_execute_or_fall_back() {
    let cases = [("~=", "~= 0.1r 1r 2r"), ("cor", "cor [1q 2q] [1q 2q]")];
    let exercised: BTreeSet<_> = cases.iter().map(|(op, _)| *op).collect();
    let registered: BTreeSet<_> = REGISTRY
        .iter()
        .filter(|entry| entry.availability == Availability::Recognized)
        .map(|entry| entry.canonical)
        .collect();
    assert_eq!(exercised, registered);

    for (op, expression) in cases {
        let source = format!(
            "<< \"io\"\nk(x:(z,z)):z := .1 x\nx := {expression}\n! =>\n    (^= ! io.print x =>\n        _ : ()\n    )"
        );
        let f = script("builtin-coverage", &source);
        for args in [&["check"][..], &["hir"][..], &[][..]] {
            let out = run_script(&f, args);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success()
                    && out.stdout.is_empty()
                    && stderr.contains(op)
                    && ["not executable", "unsupported", "not implemented"]
                        .iter()
                        .any(|s| stderr.contains(s)),
                "{op} {args:?}: {stderr}"
            );
        }
    }
}

#[test]
fn unavailable_legacy_correlation_points_to_statistica() {
    for expression in ["cor [1z 2z] [2z 4z]", "&old.cor"] {
        let source = format!("<< \"statistics\" : old\nx := {expression}\n");
        let f = script("builtin-coverage", &source);
        let checked = run_script(&f, &["check"]);
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(!checked.status.success(), "{expression}: {stderr}");
        assert!(
            stderr.contains(
                "cor is recognized but not implemented; import `stat` and use `stat.cor`"
            ),
            "{expression}: {stderr}"
        );
    }
}

#[test]
fn rust_api_and_repl_execute_canonical_operations() {
    use crate::support::piped_output;

    let source = expression_source("", "/: &+ 0z [1z 2z 3z]");
    let checked = flux_lang::check_source(&source);
    assert!(checked.is_ok(), "public check: {checked:?}");
    let result = flux_lang::run_source(&source).expect("public typed run");
    assert_eq!(result.stdout, "6\n");

    let out = piped_output(&mut flux(), b"/: &+ 0z [1z 2z 3z]\n:q\n");
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "REPL stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("6 : z"));
}

#[test]
fn indirect_fold_preserves_exact_instantiations_and_does_not_redo_overload() {
    let f = script(
        "builtin-coverage",
        r#"
<< "io"
fold(f,seed,xs) := /: f seed xs
sub := &-
! =>
    (^= ! io.print fold sub 1q [0.25q] =>
        _ : ()
    )
    (^= ! io.print fold sub 1n [2n] =>
        _ : ()
    )
"#,
    );
    let check = run_script(&f, &["check"]);
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let out = run_script(&f, &["run-hir"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "3/4\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("natural subtraction underflow"), "{stderr}");
}

#[test]
fn empty_table_compositions_keep_collection_and_schema_shape() {
    let f = script(
        "builtin-coverage",
        r#"
<< "io"
row :: { x:q }
empty:#row := #[]
full:#row := #[row { x := 1q }]
joined := +: empty full
cross := *: empty full
! =>
    (^= ! io.print (.x joined,# cross,:# cross) =>
        _ : ()
    )
"#,
    );
    let out = run_script(&f, &["run-hir"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "([1], 0, [])\n");
}

#[test]
fn canonical_annotation_ast_keeps_type_precedence_and_source_offsets() {
    use flux_lang::parser::{parse_type_annotation, TypeAnnotationKind as K};
    let source = " !(#rows ^ err) -> [?q^err] ";
    let root = parse_type_annotation(source).expect("type syntax");
    assert_eq!(&source[root.span.clone()], "!(#rows ^ err) -> [?q^err]");
    let K::Function(args, output) = root.kind else {
        panic!("arrow was not outermost");
    };
    let [param] = args.as_slice() else {
        panic!("expected one argument");
    };
    let K::Action(body) = &param.kind else {
        panic!("argument should be an action returning a result");
    };
    let K::Result(ok, err) = &body.kind else {
        panic!("action output was not a result");
    };
    assert!(matches!(ok.kind, K::Table(_)));
    assert!(matches!(&err.kind, K::Named(name) if name == "err"));
    assert_eq!(&source[err.span.clone()], "err");
    let K::Sequence(element) = output.kind else {
        panic!("result of function should be a sequence");
    };
    let K::Result(optional, _) = element.kind else {
        panic!("sequence element was not a result");
    };
    assert!(matches!(optional.kind, K::Optional(_)));
}

#[test]
fn generic_tensor_contraction_executes_in_hir() {
    let source = r#"
sub/2 : z -> z -> z => -
!^ =>
    ! print ,. (sub/*[1 1] [|2z 3z] [|4z 5z])
"#;
    let f = script("builtin-contractio", source);
    let output = canonical_flux()
        .current_dir(f.path())
        .args(["run-hir", "test.flx"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "[?1 -7]\n");
}
