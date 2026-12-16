mod interpreter;
mod lexer;
mod parser;

use interpreter::Interpreter;
use std::io::{self, BufRead, Write};

fn execute(it: &mut Interpreter, src: &str) {
    let result = parser::compile(src).and_then(|p| it.run(&p));
    match result {
        Ok(Some(v)) if v != interpreter::Value::Null => println!("{v}"),
        Ok(_) => {}
        Err(e) => eprintln!("error: {e}"),
    }
}

// true while a '{' or '(' is still open, so the REPL keeps reading
fn unfinished(src: &str) -> bool {
    let Ok(tokens) = lexer::lex(src) else { return false };
    let depth: i32 = tokens
        .iter()
        .map(|t| match t {
            lexer::Token::Op("{" | "(" | "[") => 1,
            lexer::Token::Op("}" | ")" | "]") => -1,
            _ => 0,
        })
        .sum();
    depth > 0
}

fn main() {
    let mut it = Interpreter::default();
    if let Some(path) = std::env::args().nth(1) {
        match it.load(std::path::Path::new(&path)) {
            Ok(Some(v)) if v != interpreter::Value::Null => println!("{v}"),
            Ok(_) => {}
            Err(e) => eprintln!("error: {e}"),
        }
        return;
    }
    println!("Nova REPL (Ctrl+D to exit)");
    let stdin = io::stdin();
    let mut src = String::new();
    loop {
        print!("{}", if src.is_empty() { "> " } else { ". " });
        io::stdout().flush().ok();
        if stdin.lock().read_line(&mut src).unwrap_or(0) == 0 {
            break;
        }
        if !unfinished(&src) {
            execute(&mut it, &src);
            src.clear();
        }
    }
}
