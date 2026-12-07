# Fase 0 — Foundations

> **Status:** catatan belajar historis; fase ini sudah selesai. Struktur proyek
> kini memakai `src/lib.rs` + `src/main.rs`, dengan orkestrasi di `src/app.rs`.
>
> Proyek: `josjis`
> Jalur belajar: pemula → CLI agent → provider OpenAI-compatible (NVIDIA) → mock provider dulu
> Cara kerja: kamu menulis kode, saya membimbing dan mereview.

## Tujuan Fase

Di akhir fase ini proyek harus bisa:

- dijalankan dengan `cargo run -- "halo"` dan mencetak argumen yang dikirim,
- punya `--help` yang rapi,
- membaca konfigurasi dari environment variable (termasuk `NVIDIA_API_KEY`),
- menampilkan log sederhana.

Belum ada async, belum ada HTTP, belum ada AI. Fase 0 adalah tentang **fondasi proyek**.

## Konsep yang Dipelajari

- **Binary crate**: proyek dengan `src/main.rs` menghasilkan satu executable.
- **Module**: memecah kode jadi bagian kecil (`cli`, `config`) lewat `mod`.
- **Dependency**: kode pihak lain yang dipakai lewat `Cargo.toml`.
- **`Result` + `?`**: cara Rust menangani error tanpa exception.
- **Environment variable**: menyimpan API key tanpa menuliskannya di kode.

## Langkah 1 — Tambah Dependency

Dari folder proyek, pilih salah satu cara:

- Lewat terminal: `cargo add clap --features derive`, `cargo add anyhow`, `cargo add tracing`, `cargo add tracing-subscriber --features env-filter`, `cargo add dotenvy`
- Atau edit `Cargo.toml` manual dengan daftar yang sama.

| Crate | Fungsi di proyek |
|---|---|
| `clap` | Parsing argumen CLI (`--model`, `--help`, dll.) |
| `anyhow` | Error yang mudah dibawa di level aplikasi |
| `tracing` + `tracing-subscriber` | Log terstruktur, penting untuk debug agent |
| `dotenvy` | Membaca file `.env` saat development |

Setelah menambah, jalankan `cargo build` dan pastikan berhasil.

## Langkah 2 — Siapkan File `.env`

- Buat `.env` di root proyek berisi `NVIDIA_API_KEY=<key kamu>` dan `NVIDIA_BASE_URL=https://integrate.api.nvidia.com/v1`.
- Buat `.env.example` dengan isi sama tetapi key dikosongkan.
- Kalau nanti `git init`, pastikan `.env` masuk `.gitignore`. **Jangan pernah commit API key.**

## Langkah 3 — Pecah `main.rs` Jadi Module

Target struktur:

```
src/
  main.rs      // entry point: inisialisasi log, baca config, jalankan CLI
  cli.rs       // definisi argumen (struct + derive clap)
  config.rs    // membaca env var jadi struct Config
```

Yang perlu ditulis:

- `cli.rs`: struct `Args` dengan `#[derive(Parser)]`, berisi:
  - `prompt: Option<String>` (argumen posisional, boleh kosong),
  - `model: Option<String>` (opsional, lewat `--model`),
  - `verbose: bool` (flag `--verbose`).
- `config.rs`: struct `Config` berisi `api_key: Option<String>`, `base_url: String`, `model: String`. Satu fungsi membaca `std::env::var`, memakai default bila kosong, dan mengembalikan `Config`.
- `main.rs`: deklarasikan `mod cli; mod config;`, panggil `dotenvy`, inisialisasi `tracing_subscriber`, parse argumen, lalu cetak ringkasan: prompt (atau `(kosong)`), model efektif, dan apakah API key terdeteksi (`ya`/`tidak`, **jangan pernah print key-nya**).

Default yang disarankan: `base_url` jatuh ke `https://integrate.api.nvidia.com/v1`, `model` jatuh ke `NVIDIA_MODEL`, lalu ke string default (misal `meta/llama-3.1-8b-instruct`).

## Langkah 4 — Cek Hasil

Kriteria selesai:

- `cargo run -- --help` menampilkan prompt, `--model`, dan `--verbose`.
- `cargo run -- "halo"` mencetak prompt `halo` dan status API key `ya`.
- `cargo run` tanpa argumen tetap jalan dan mencetak `(kosong)`.
- `cargo run -- --verbose "tes"` menampilkan log tambahan.
- `cargo clippy -- -D warnings` bersih.

## Langkah 5 — Laporkan

Kirimkan:

1. isi `Cargo.toml`,
2. isi `src/main.rs`, `src/cli.rs`, `src/config.rs`,
3. output `cargo run -- --help`,
4. error apa pun (tempel apa adanya).

Review akan mencakup: struktur module, error handling, dan kesiapan sebelum lanjut ke **Fase 1 (Domain Model)**.
