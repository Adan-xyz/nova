# Nova

Bahasa pemrograman kecil dengan sintaks mirip JavaScript, berupa tree-walking interpreter yang ditulis dengan Rust.

## Menjalankan

Ekstensi file: `.nova` atau `.nv`. Ekstensi boleh tidak ditulis, di terminal maupun di `import`.

```sh
cargo run                  # REPL (Ctrl+D untuk keluar)
cargo run -- todo.nova     # jalankan file
cargo test
```

Di Android (Termux) dengan proyek di `/storage/emulated/0`, atur dulu:

```sh
export CARGO_TARGET_DIR="$HOME/.cargo-target/nova"
```

## Contoh

```js
function fib(n) {
  if (n < 2) return n;
  return fib(n - 1) + fib(n - 2);
}

for (let i = 0; i < 10; i += 1) {
  print(i, fib(i));
}
```

## Fitur

- Tipe: number, string, boolean, `null`, array, object, function
- Variabel: `let`, `const`
- Operator: aritmetika, perbandingan, logika, `+=` `-=` `*=` `/=`, `++` `--`, ternary `?:`
- Kontrol: `if`/`else`, `while`, `for`, `break`, `continue`
- Fungsi: rekursi, closure, fungsi anonim, `=>`
- Error: `throw`, `try`/`catch`
- Modul: `import "file.nova";`
- Bawaan: `print`, `input`, `num`, `readFile`, `writeFile`, `now` (milidetik), `args`
- `http.get(url)`, `http.post(url, body, contentType)`: hasilnya `{status, body}`; butuh `curl`
- `JSON.parse(text)`, `JSON.stringify(value)`
- `Math`: `floor`, `ceil`, `round`, `abs`, `sqrt`, `pow`, `min`, `max`, `random`, `PI`
- Array: `length`, `push`, `pop`, `splice(start, count)`, `join`, `includes`, `indexOf`, `map`, `filter`, `forEach`
- Template literal: `` `Halo ${nama}` ``
- String: `length`, `split`, `trim`, `includes`, `toUpperCase`, `toLowerCase`

## Beda dengan JavaScript

- `==` sama ketatnya dengan `===`.
- Indeks array di luar batas menghasilkan error.
- Nilai yang di-`throw` diterima `catch` sebagai string; `finally` belum ada.
- Isi file yang di-`import` masuk ke scope global.

## Struktur

| File | Isi |
|---|---|
| `src/lexer.rs` | kode sumber menjadi token |
| `src/parser.rs` | token menjadi AST |
| `src/interpreter.rs` | menjalankan AST |
| `src/main.rs` | REPL dan menjalankan file |
