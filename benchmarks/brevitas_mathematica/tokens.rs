use flux_lang::lexer::lex_canonical;
fn main() {
    for path in std::env::args().skip(1) {
        let code = std::fs::read_to_string(&path).unwrap();
        let tokens = lex_canonical(&code).unwrap();
        let n: usize = tokens.iter().map(|t| code[t.start..t.end].chars().count()).sum();
        println!("{path}\t{}\t{n}", tokens.len());
    }
}
