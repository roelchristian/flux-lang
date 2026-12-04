use super::*;

#[test]
fn scalar_preflight_preserves_exact_images_and_all_declines() {
    let cases = [
        "base := 40n\n! =>\n    + base 2n\n",
        "add(a:z,b:z):z := + a b\nf := @ &add 2z\n!^ =>\n    ! print (@ f 3z)\n",
        "add(a:z,b:z):z := + a b\n",
        "items := [1z 2z]\n! =>\n    0n\n",
        "row := .{value := 1z}\n! =>\n    0n\n",
        "text := \"retained\"\n! =>\n    0n\n",
        "step := ! =>\n    0n\n! =>\n    0n\n",
        "<< stream\nsource := stream.range 1n 10n\n! =>\n    0n\n",
        "factory(x:z):z -> z := \\y -> + x y\n! =>\n    0n\n",
    ];
    let mut supported = 0;
    let mut declined = 0;
    for source in cases {
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let original = module_with_preflight::<false>(ir);
        let preflight = module_with_preflight::<true>(ir);
        assert_eq!(preflight, original, "{source}");
        if let Some(image) = preflight {
            super::super::verify::module(ir, &image).unwrap();
            supported += 1;
        } else {
            declined += 1;
        }
    }
    assert!(supported >= 2);
    assert!(declined >= 5);
}
