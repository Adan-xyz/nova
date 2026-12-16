#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    Str(String),
    Ident(String),
    Let, Const, Try, Catch, Throw, Import, Break, Continue, Function, Return, If, Else, While, For, True, False, Null,
    Op(&'static str),
    Eof,
}

// Longest first, so "===" wins over "==" and "=".
const OPS: &[&str] = &[
    "===", "!==", "=>", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "++", "--", "?",
    "+", "-", "*", "/", "%", "=", "<", ">", "!", "(", ")", "{", "}", "[", "]", ",", ";", ".", ":",
];

// How a token is named in error messages
impl std::fmt::Display for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Token::Number(n) => write!(f, "number {n}"),
            Token::Str(s) => write!(f, "string \"{s}\""),
            Token::Ident(name) => write!(f, "name '{name}'"),
            Token::Op(op) => write!(f, "'{op}'"),
            Token::Eof => write!(f, "end of file"),
            keyword => write!(f, "'{}'", format!("{keyword:?}").to_lowercase()),
        }
    }
}

pub fn lex(src: &str) -> Result<Vec<Token>, String> {
    lex_positions(src).map(|(tokens, _, _)| tokens)
}

#[cfg(test)]
pub fn lex_lines(src: &str) -> Result<(Vec<Token>, Vec<usize>), String> {
    lex_positions(src).map(|(tokens, lines, _)| (tokens, lines))
}

// Also returns the line and column of every token
pub fn lex_positions(src: &str) -> Result<(Vec<Token>, Vec<usize>, Vec<usize>), String> {
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut line) = (0, 1);
    let mut out = Vec::new();
    let mut lines = Vec::new();
    let mut cols = Vec::new();
    let (mut col, mut line_start) = (1, 0);
    'main: while i < c.len() {
        lines.resize(out.len(), line);
        cols.resize(out.len(), col);
        col = i - line_start + 1;
        let ch = c[i];
        if ch.is_whitespace() {
            if ch == '\n' { line += 1; line_start = i + 1; }
            i += 1;
        } else if ch == '/' && c.get(i + 1) == Some(&'/') {
            while i < c.len() && c[i] != '\n' { i += 1; }
        } else if ch.is_ascii_digit() {
            let start = i;
            while i < c.len() && c[i].is_ascii_digit() { i += 1; }
            if c.get(i) == Some(&'.') && c.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
                i += 1;
                while i < c.len() && c[i].is_ascii_digit() { i += 1; }
            }
            let text: String = c[start..i].iter().collect();
            out.push(Token::Number(text.parse().map_err(|_| format!("line {line}: bad number"))?));
        } else if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') { i += 1; }
            let word: String = c[start..i].iter().collect();
            out.push(match word.as_str() {
                "let" => Token::Let, "try" => Token::Try, "catch" => Token::Catch, "throw" => Token::Throw, "import" => Token::Import, "break" => Token::Break, "continue" => Token::Continue, "const" => Token::Const, "function" => Token::Function,
                "return" => Token::Return, "if" => Token::If, "else" => Token::Else,
                "while" => Token::While, "for" => Token::For, "true" => Token::True,
                "false" => Token::False, "null" => Token::Null,
                _ => Token::Ident(word),
            });
        } else if ch == '"' || ch == '\'' {
            let mut s = String::new();
            i += 1;
            while i < c.len() && c[i] != ch {
                if c[i] == '\n' { break; }
                if c[i] == '\\' && i + 1 < c.len() {
                    i += 1;
                    s.push(match c[i] { 'n' => '\n', 't' => '\t', x => x });
                } else {
                    s.push(c[i]);
                }
                i += 1;
            }
            if c.get(i) != Some(&ch) { return Err(format!("line {line}: unterminated string")); }
            i += 1;
            out.push(Token::Str(s));
        } else {
            for op in OPS {
                if op.chars().enumerate().all(|(k, o)| c.get(i + k) == Some(&o)) {
                    out.push(Token::Op(op));
                    i += op.len();
                    continue 'main;
                }
            }
            return Err(format!("line {line}:{col}: unexpected character '{ch}'"));
        }
    }
    cols.resize(out.len(), col);
    out.push(Token::Eof);
    lines.resize(out.len(), line);
    cols.push(i - line_start + 1);
    Ok((out, lines, cols))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_statement() {
        assert_eq!(lex("let x = 1.5; // hi").unwrap(), vec![
            Token::Let, Token::Ident("x".into()), Token::Op("="),
            Token::Number(1.5), Token::Op(";"), Token::Eof,
        ]);
    }

    #[test]
    fn longest_operator_and_errors() {
        assert_eq!(lex("a === b").unwrap()[1], Token::Op("==="));
        assert!(lex("\"abc").is_err());
        assert!(lex("@").is_err());
    }
}
