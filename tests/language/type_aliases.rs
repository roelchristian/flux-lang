use crate::support::{assert_script, reject_script, TempDir};

#[test]
fn aliases_are_lexical_to_the_module_and_export_checked_underlying_signatures() {
    let f = TempDir::with_script(
        "flux-type-aliases",
        "main.flx",
        r#"<< "./decimal.flx" : dmath
<< "./integer.flx" : imath
money ::= q
r : money := / 1q 2q
!^ =>
    ! print (dmath.double 1.25d, imath.double 2z, r)
"#,
    );
    f.write(
        "decimal.flx",
        "money ::= d\ndouble(x: money): money := + x x\n>> double\n",
    );
    f.write(
        "integer.flx",
        "money ::= z\ndouble(x: money): money := + x x\n>> double\n",
    );
    assert_script(&f, ".", "main.flx", "(2.50, 4, 1/2)\n");
    f.write(
        "bad.flx",
        "<< \"./decimal.flx\" : dmath\nvalue : dmath.money := 1d\n",
    );
    reject_script(&f, "bad.flx", &["unknown or unexported module type"]);
}

#[test]
fn aliases_format_and_keep_nominal_constructor_privileges_separate() {
    let alias = "m[~a] ::= [|~a]\na : m[z] := [|1z 2z]\n";
    let formatted = flux_lang::format_source(alias).unwrap();
    assert!(formatted.starts_with("m[~a] ::= "));
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    flux_lang::check_source(&formatted).unwrap();
    assert!(flux_lang::check_source("money ::= d\nx := money {}\n").is_err());
}

#[test]
fn an_alias_cannot_disguise_a_private_nominal_in_an_export() {
    let f = TempDir::with_script(
        "flux-type-alias-private",
        "private.flx",
        "secret ::\n    amount : z\nhidden ::= secret\nf(x: z): hidden := secret {amount := x}\n>> f\n",
    );
    f.write(
        "main.flx",
        "<< \"./private.flx\" : module\n!^ =>\n    ! print 1z\n",
    );
    reject_script(&f, "main.flx", &["exposes private nominal type"]);
}
