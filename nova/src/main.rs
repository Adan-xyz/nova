mod interpreter;
mod json;
mod lexer;
mod package;
mod parser;

use interpreter::Interpreter;
use package::MANIFEST;
use std::path::Path;
use std::io::{self, BufRead, Write};

fn execute(it: &mut Interpreter, src: &str) {
    it.set_source(src);
    let result = parser::compile(src).map_err(interpreter::Error::new).and_then(|p| it.run(&p));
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
    if let Some(v) = it.load(path).map_err(|e| e.to_string())? {
        if v != interpreter::Value::Null {
            println!("{v}");
        }
    }
    Ok(())
}

// Fetch the newest commits
fn update() -> Result<(), String> {
    package::update(Path::new("."))?;
    println!("{} updated", package::LOCK);
    Ok(())
}

fn add() -> Result<(), String> {
    let mut args = std::env::args().skip(2);
    let spec = args.next().ok_or("usage: nova add <git url or folder> [tag]")?;
    let tag = args.next();
    let name = package::add(Path::new("."), &spec, tag.as_deref())?;
    println!("added. Use it with: import \"{name}\" as <alias>;");
    Ok(())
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

// A big stack, so deep recursion in Nova ends in a Nova error
// instead of crashing the interpreter.
fn main() {
    let child = std::thread::Builder::new().stack_size(256 * 1024 * 1024).spawn(real_main);
    let finished = match child {
        Ok(handle) => handle.join().is_ok(),
        Err(_) => false,
    };
    if !finished {
        std::process::exit(101);
    }
}

fn real_main() {
    let mut it = Interpreter::default();
    it.set_args(std::env::args().skip(2).collect());
    if let Some(arg) = std::env::args().nth(1) {
        let result = match arg.as_str() {
            "init" => init(),
            "run" => package::resolve(Path::new(".")).and_then(|(main, deps)| {
                it.deps = deps;
                run_file(&mut it, &main)
            }),
            "update" => update(),
            "add" => add(),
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
