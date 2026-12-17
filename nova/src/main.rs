mod interpreter;
mod lexer;
mod package;
mod parser;

use interpreter::Interpreter;
use package::MANIFEST;
use std::path::Path;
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

fn run_file(it: &mut Interpreter, path: &Path) -> Result<(), String> {
    if let Some(v) = it.load(path)? {
        if v != interpreter::Value::Null {
            println!("{v}");
        }
    }
    Ok(())
}

// Forget the pinned commits and fetch the newest ones
fn update() -> Result<(), String> {
    match std::fs::remove_file(package::LOCK) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
        _ => {}
    }
    package::resolve(Path::new(".")).map(|_| println!("{} updated", package::LOCK))
}

fn init() -> Result<(), String> {
    if Path::new(MANIFEST).exists() {
        return Err(format!("{MANIFEST} already exists"));
    }
    let folder = std::env::current_dir().map_err(|e| e.to_string())?;
    let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("app");
    let manifest = format!(
        "name = \"{name}\"\nversion = \"0.1.0\"\nmain = \"src/main.nova\"\n\n[dependencies]\n"
    );
    std::fs::write(MANIFEST, manifest).map_err(|e| e.to_string())?;
    // never overwrite existing code
    if !Path::new("src/main.nova").exists() {
        std::fs::create_dir_all("src").map_err(|e| e.to_string())?;
        std::fs::write("src/main.nova", "print(\"Halo dari Nova!\");\n")
            .map_err(|e| e.to_string())?;
    }
    println!("{name} siap. Jalankan dengan: nova run");
    Ok(())
}

fn main() {
    let mut it = Interpreter::default();
    if let Some(arg) = std::env::args().nth(1) {
        let result = match arg.as_str() {
            "init" => init(),
            "run" => package::resolve(Path::new(".")).and_then(|(main, deps)| {
                it.deps = deps;
                run_file(&mut it, &main)
            }),
            "update" => update(),
            path => run_file(&mut it, Path::new(path)),
        };
        if let Err(e) = result {
            eprintln!("error: {e}");
            std::process::exit(1);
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
