# Nova

Bahasa pemrograman kecil dengan sintaks mirip JavaScript, berupa tree-walking interpreter yang ditulis dengan Rust. Ekstensi file: `.nova` atau `.nv` (boleh tidak ditulis).

## Memasang

```sh
cargo install --path nova
```

Untuk mencoba tanpa memasang, jalankan dari folder `nova/` (yang berisi `Cargo.toml`):

```sh
cargo run -- ../src/main
cargo test
```

Di Android (Termux) dengan proyek di `/storage/emulated/0`, hasil build harus ada di luar penyimpanan bersama. Tambahkan ke `~/.cargo/config.toml`:

```toml
[build]
target-dir = "/data/data/com.termux/files/home/.cargo-target/nova"
```

## Perintah

| Perintah | Fungsi |
|---|---|
| `nova` | REPL (Ctrl+D untuk keluar) |
| `nova berkas [argumen...]` | menjalankan satu file; argumen terbaca lewat `args` |
| `nova init` | membuat `hoshinova` dan `src/main.nova` |
| `nova run` | menjalankan file `main` dari `hoshinova`, lengkap dengan dependensi |
| `nova add <url git atau folder> [tag]` | menambah dependensi ke `hoshinova` |
| `nova update` | mengambil commit terbaru dan memperbarui `hoshinova.lock` |

## Contoh

```js
import "sapa" as s;

function fib(n) {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

for (let i = 0; i < 10; i++) print(i, fib(i));
s.sapa(`Hasil: ${fib(10)}`);
```

## Proyek dan dependensi

`hoshinova` adalah manifest proyek, `hoshinova.lock` mengunci commit setiap dependensi Git.

```toml
name = "app"
version = "0.1.0"
main = "src/main.nova"

[dependencies]
sapa = { git = "https://github.com/USER/sapa", tag = "v0.1.0" }
math = { path = "../math" }
```

- `import "sapa" as s;` menjalankan modul di scope sendiri; `import "sapa";` memasukkan semua namanya ke file yang mengimpor.
- Import dihitung dari folder file tempat kode ditulis, juga di dalam fungsi.
- Kalau ada file lokal bernama sama, file lokal dipakai lebih dulu daripada dependensi.
- Paket Git tidak boleh memakai dependensi `path`. Kode dependensi bisa membaca dan menulis file, jadi pakai hanya repo yang dipercaya.

## Fitur

- Tipe: number, string, boolean, `null`, array, object, function
- Variabel: `let`, `const`; template literal `` `Halo ${nama}` ``
- Operator: aritmetika, perbandingan, logika, `+=` `-=` `*=` `/=`, `++` `--`, ternary `?:`
- Kontrol: `if`/`else`, `while`, `for`, `break`, `continue`
- Fungsi: rekursi, closure, fungsi anonim, `=>`
- Class: `class`, `constructor`, method, `static`, `extends`, `super(...)`, `super.metode()`, `new`, `instanceof`
- Error: `throw`, `try`/`catch`; error yang tidak ditangkap menampilkan file, baris, kolom, kutipan kode, dan dari mana fungsinya dipanggil
- Bawaan: `print`, `input`, `num`, `readFile`, `writeFile`, `now()` (milidetik), `args`
- `Math`: `floor`, `ceil`, `round`, `abs`, `sqrt`, `pow`, `min`, `max`, `random`, `PI`
- `JSON.parse(teks)`, `JSON.stringify(nilai)`
- `http.get(url, headers?)`, `http.post(url, isi, contentType?, headers?)`: hasilnya `{status, body}`; butuh program `curl`. Object dan array pada `isi` dikirim sebagai JSON. `headers` berupa object, misalnya `{Authorization: "Bot ..."}`; header dikirim lewat stdin, jadi tidak terlihat di daftar proses.
- Array: `length`, `push`, `pop`, `splice(awal, jumlah)`, `join`, `includes`, `indexOf`, `map`, `filter`, `forEach`
- String: `length`, `split`, `trim`, `includes`, `toUpperCase`, `toLowerCase`

## Beda dengan JavaScript

- `==` sama ketatnya dengan `===`.
- Indeks array di luar batas menghasilkan error, bukan `undefined`.
- `catch (e)` menerima object `{message, file, line, column}`, bukan string yang di-`throw`; `finally` belum ada.
- Callback fungsi bawaan hanya menerima satu argumen, jadi `[1].map(Math.pow)` gagal; tulis `n => Math.pow(n, 2)`.
- Kedalaman rekursi dibatasi (500); lebih dari itu menghasilkan error yang bisa ditangkap.

- Method terikat ke objeknya: `let f = obj.metode; f()` tetap memakai `this` yang sama (di JavaScript `this` hilang).
- Class belum punya field, getter/setter, atau anggota privat; properti dibuat lewat `this.x = ...` di constructor.

## Batasan yang diketahui

- Closure yang saling menunjuk dengan scope-nya belum dibebaskan dari memori, jadi pembuatan jutaan closure dalam satu proses akan menaikkan pemakaian RAM.
- Kolom pada error runtime menunjuk awal statement, bukan token yang salah.

## Struktur

| Lokasi | Isi |
|---|---|
| `nova/src/lexer.rs` | kode sumber menjadi token |
| `nova/src/parser.rs` | token menjadi AST |
| `nova/src/interpreter.rs` | menjalankan AST |
| `nova/src/json.rs` | JSON |
| `nova/src/package.rs` | `hoshinova`, dependensi, dan lock |
| `nova/src/main.rs` | REPL dan perintah |
| `nova/tests/` | tes integrasi: program di `cases/*.nova` dan keluaran yang diharapkan di `*.out` |
| `src/` | kode Nova contoh |
