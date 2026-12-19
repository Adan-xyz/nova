// Runs every tests/cases/*.nova and compares its output with the .out file
use std::{fs, path::Path, process::Command};

#[test]
fn nova_programs() {
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let mut failures = String::new();
    let mut count = 0;
    for entry in fs::read_dir(&cases).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("nova") {
            continue;
        }
        count += 1;
        let file = path.file_name().unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_nova"))
            .arg(file)
            .current_dir(&cases)
            .output()
            .unwrap();
        // stdout first, then any error message
        let actual = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        let expected = fs::read_to_string(path.with_extension("out")).unwrap();
        // a program that ends with an error exits with 1
        let code = i32::from(expected.starts_with("error:") || expected.contains("\nerror: "));
        if actual != expected.as_str() || out.status.code() != Some(code) {
            failures += &format!("\n== {file:?}\n-- expected:\n{expected}-- got (exit code {:?}):\n{actual}", out.status.code());
        }
    }
    assert!(count > 0, "no test programs found");
    assert!(failures.is_empty(), "{failures}");
}
