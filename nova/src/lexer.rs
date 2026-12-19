#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    Str(String),
    Ident(String),
    Let, Const, Class, Extends, New, Super, Try, Catch, Throw, Import, Break, Continue, Function, Return, If, Else, While, For, True, False, Null,
    Op(&'static str),
    Eof,
}

// Longest first, so "===" wins over "==" and "=".
const OPS: &[&str] = &[
    "===", "!==", "=>", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "++", "--", "?",
    "+", "-", "*", "/", "%", "=", "<", ">", "!", "(", ")", "{", "}", "[", "]", ",", ";", ".", ":",
];

// Index of the '}' that closes a `${`, skipping braces inside quotes
fn closing_brace(c: &[char], mut i: usize) -> Option<usize> {
    let mut depth = 0;
    let mut quote = None;
    while i < c.len() {
        match (quote, c[i]) {
            (Some(_), '\\') => i += 1,
            (Some(q), x) if x == q => quote = None,
            (Some(_), _) => {}
            (None, x @ ('"' | '\'' | '`')) => quote = Some(x),
            (None, '{') => depth += 1,
            (None, '}') if depth == 0 => return Some(i),
            (None, '}') => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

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
                "let" => Token::Let, "class" => Token::Class, "extends" => Token::Extends, "new" => Token::New, "super" => Token::Super, "instanceof" => Token::Op("instanceof"), "try" => Token::Try, "catch" => Token::Catch, "throw" => Token::Throw, "import" => Token::Import, "break" => Token::Break, "continue" => Token::Continue, "const" => Token::Const, "function" => Token::Function,
                "return" => Token::Return, "if" => Token::If, "else" => Token::Else,
                "while" => Token::While, "for" => Token::For, "true" => Token::True,
                "false" => Token::False, "null" => Token::Null,
                _ => Token::Ident(word),
            });
        } else if ch == '`' {
            let start_line = line;
            // `a${x}b` becomes ("a" + (x) + "b")
            out.push(Token::Op("("));
            let mut text = String::new();
            i += 1;
            loop {
                match c.get(i) {
                    None => return Err(format!("line {start_line}:{col}: unterminated template string")),
                    Some('`') => break,
                    Some('\\') if i + 1 < c.len() => {
                        i += 1;
                        text.push(match c[i] { 'n' => '\n', 't' => '\t', x => x });
                    }
                    Some('$') if c.get(i + 1) == Some(&'{') => {
                        let end = closing_brace(&c, i + 2)
                            .ok_or(format!("line {line}: missing '}}' in template string"))?;
                        let code: String = c[i + 2..end].iter().collect();
                        let (mut inner, _, _) = lex_positions(&code)
                            .map_err(|e| format!("line {line}: inside ${{...}}: {e}"))?;
                        inner.pop(); // Eof
                        out.push(Token::Str(std::mem::take(&mut text)));
                        out.extend([Token::Op("+"), Token::Op("(")]);
                        out.extend(inner);
                        out.extend([Token::Op(")"), Token::Op("+")]);
                        line += code.matches('\n').count();
                        i = end;
                    }
                    Some(&x) => {
                        if x == '\n' {
                            line += 1;
                            line_start = i + 1;
                        }
                        text.push(x);
                    }
                }
                i += 1;
            }
            i += 1;
            out.extend([Token::Str(text), Token::Op(")")]);
            lines.resize(out.len(), start_line);
            cols.resize(out.len(), col);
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
    fn urls_in_strings_are_not_comments() {
        let tokens = lex("print(\"https://a.b/c\"); // https://ignored.example").unwrap();
        assert_eq!(tokens, vec![
            Token::Ident("print".into()), Token::Op("("), Token::Str("https://a.b/c".into()),
            Token::Op(")"), Token::Op(";"), Token::Eof,
        ]);
        let tokens = lex("`https://a.b/${x}/c`").unwrap();
        assert!(tokens.contains(&Token::Str("https://a.b/".into())));
        assert!(tokens.contains(&Token::Str("/c".into())));
    }

    #[test]
    fn longest_operator_and_errors() {
        assert_eq!(lex("a === b").unwrap()[1], Token::Op("==="));
        assert!(lex("\"abc").is_err());
        assert!(lex("@").is_err());
    }
}
