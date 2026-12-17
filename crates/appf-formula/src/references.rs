use crate::scan::{scan_what_is_readable, Lexeme, Token};

fn is_mark(lexeme: &Lexeme, mark: &str) -> bool {
    matches!(&lexeme.token, Token::Mark(found) if *found == mark)
}

pub fn rewrite(source: &str, change: impl Fn(&str) -> Option<String>) -> String {
    let lexemes = scan_what_is_readable(source);
    let mut out = String::with_capacity(source.len());
    let mut copied = 0;
    for (index, window) in lexemes.windows(4).enumerate() {
        let [word, open, reference, close] = window else {
            continue;
        };
        let Token::Text(name) = &reference.token else {
            continue;
        };
        let after_a_dot = index > 0 && is_mark(&lexemes[index - 1], ".");
        let is_reference = word.token == Token::Word("prop".into())
            && is_mark(open, "(")
            && is_mark(close, ")")
            && !after_a_dot;
        let Some(new_name) = is_reference.then(|| change(name)).flatten() else {
            continue;
        };
        out.push_str(&source[copied..reference.start]);
        out.push('"');
        out.push_str(&new_name.replace('\\', "\\\\").replace('"', "\\\""));
        out.push('"');
        copied = reference.end;
    }
    out.push_str(&source[copied..]);
    out
}
