# Instalasi sq-alpha (SQ-Alpha 2.0)

> Panduan buat zyel — nol Rust, bahasa santai, istilah teknis tetap Inggris.
> Dokumen ini cuma soal **pasang dan jalanin** aplikasi. Cara pakai harian ada di
> `../README.md`, cara darurat ada di `recovery-playbook.md`, keputusan desain ada di
> `../ARCHITECTURE.md`. Kalau ada yang beda antara dokumen ini dan README, README yang
> menang buat pemakaian harian; kalau beda sama kode, kode yang menang — laporin biar dibetulin.

Aplikasi ini namanya `sq-alpha` (binary-nya `sq-alpha`, perintah singkatnya `sq`).
Kerjanya: ambil data pasar dari Binance, minta model nulis draf post X, kirim draf itu ke
Telegram buat lo review manual. **Tidak ada auto-post ke X.** Semua draf nunggu lo setujui
dulu di Telegram.

## 1. Yang perlu disiapin dulu

### Rust toolchain — versi 1.100.1
- `Cargo.toml` nulis `rust-version = "1.100.1"`. Itu versi minimum sekaligus versi yang
  dipakai pas ngebangun repo ini.
- Cara pasang standar: `rustup` dari https://rustup.rs, terus `rustup toolchain install 1.100.1`.
  Di VM ini toolchain-nya ada di `$HOME/.cargo/bin` — kalau `cargo` nggak ketemu, tambahin
  dulu ke PATH: `export PATH="$HOME/.cargo/bin:$PATH"`.
- Cek versi: `cargo --version` dan `rustc --version`. Keduanya harus nunjukin 1.100.1
  (atau lebih baru — tapi kalau ada yang aneh, balik ke 1.100.1 dulu).

### C compiler — wajib, buat SQLite bawaan
- Dependency `rusqlite` dipakai dengan fitur `bundled` (`Cargo.toml`): SQLite di-compile
  dari source bareng aplikasi, bukan pakai SQLite sistem. Itu butuh compiler C.
- Di Debian/Ubuntu: `sudo apt install build-essential` (isinya `gcc` + kawan-kawan).
  Tanpa ini, build gagal di tengah jalan dengan error soal `cc` nggak ketemu.

### Disk — sediain ruang lega, tanpa angka pasti
- Nggak ada angka resmi kebutuhan disk di repo. Yang terukur (laporan
  `../../x-build/reports/perf-dep-audit.md`): binary release setelah `strip` itu
  11.096.392 byte (~10,6 MB); binary debug sebelum strip 13.656.824 byte (~13 MB).
- Yang makan tempat itu folder `target/` hasil compile — isinya semua dependency yang
  di-compile (paling gede compile native TLS `aws-lc-sys`). Praktiknya: sediain ruang
  kosong beberapa GB buat `target/` + registry cargo. Kalau disk mepet, hapus `target/`
  dan build ulang (aman — cuma hasil compile, bukan data).

### Sistem operasi
- Jalur yang terverifikasi: **Linux**. Semua path, perintah, dan systemd di dokumen ini
  Linux.
- macOS / Windows: **UNVERIFIED** — belum pernah dicoba di repo ini. Kode-nya sendiri
  nggak pakai hal yang spesifik Linux (path relatif, SQLite, HTTPS biasa), tapi jangan
  anggap jalan sebelum dicoba.

## 2. Ambil kode-nya

Repo yang lo buat: `https://github.com/ZyeL13/x`.

```sh
git clone https://github.com/ZyeL13/x
cd x
```

Belum ada tag/release — yang dipakai itu isi repo apa adanya (`main` atau branch yang
lagi aktif). Kalau nanti ada release, bagian ini bakal di-update.

## 3. Build dari source

Selalu build dari dalam folder repo (`~/workspace/x` di VM ini, atau di mana pun lo clone).

### Debug — buat operasional sehari-hari

```sh
cargo build --locked --bin sq-alpha
```

- `--locked` artinya: pakai versi dependency persis seperti di `Cargo.lock`. Jangan
  di-skip — tanpa itu, versi dependency bisa geser dan hasilnya beda dari yang dites.
- Binary-nya jadi di `target/debug/sq-alpha`.
- Build pertama dari nol di VM ini terukur **305,831 detik** (~5 menit) dengan
  `CARGO_BUILD_JOBS=1` di VM ~1,5 CPU (laporan perf-dep-audit). Build ulang setelah
  sentuh satu file: ~11 detik. `cargo check` pertama: ~120 detik.

### Release — cuma kalau butuh binary kecil/cepat

```sh
cargo build --locked --release --bin sq-alpha
```

- Binary-nya jadi di `target/release/sq-alpha`.
- Build release dari nol terukur **2.252,287 detik** (~37,5 menit) di VM yang sama —
  jauh lebih lama karena optimasi + compile native TLS. Jangan kaget.
- Opsional, buat ngecilin lagi: `strip target/release/sq-alpha` — hasilnya
  11.096.392 byte (~10,6 MB), turun ~18,75% dari sebelum strip.
- Buat operasional biasa, **debug sudah cukup**. Release cuma buat mesin yang
  beneran butuh binary kecil atau startup lebih kencang.

### Shortcut `sq`

Di semua contoh di README dan dokumen ini, `sq` itu shortcut shell ke binary dengan
direktori project tetap. Definisikan ulang di setiap terminal baru (atau taruh di
`~/.bashrc`):

```sh
sq() { /home/hatch/workspace/x/target/debug/sq-alpha --project-dir /home/hatch/workspace/x "$@"; }
sq --help
```

- Sesuaikan path binary dan `--project-dir` sama lokasi clone lo.
- Catatan: README mencontohkan target dir `/home/hatch/workspace/x-build/target-c`
  (itu folder build Lane C, bukan path instalasi umum). Buat instalasi fresh, pakai
  `target/debug` di dalam repo seperti di atas — hasilnya sama, jalurnya lebih standar.

## 4. Setup pertama kali

### Layout state — di mana data tinggal

Setelah `init`, aplikasi bikin folder `state/` di dalam project:

```
state/
  sq-alpha.sqlite3        # database utama (SQLite, WAL aktif)
  sq-alpha.sqlite3-wal    # write-ahead log — jangan dihapus manual
  sq-alpha.sqlite3-shm    # shared memory — jangan dihapus manual
  backups/                # backup database (lihat systemd-and-backups.md)
```

- Jangan edit, pindahin, atau hapus file-file itu pakai tangan selagi aplikasi jalan.
  Semua akses data lewat perintah `sq ...` atau lewat restore resmi.
- Lokasi ini bisa diubah lewat `settings.json` (`storage.directory`, default `"state"`),
  tapi selama belum paham betul, biarin default.

### `.env` — tiga secret, placeholder aja di sini

Salin `.env.example` jadi `.env`, isi dengan nilai asli lo. **Jangan pernah commit
`.env`, jangan paste isinya ke chat, jangan taruh di dokumen.**

```sh
cp .env.example .env
```

Isi `.env.example` (nama variabelnya persis — ini yang dibaca kode di `src/config.rs`):

| Variabel | Isi |
|---|---|
| `COARENA_API_KEY` | Kunci Coarena akun general (bukan akun Dialectica). Model yang dipakai `gpt-6-luna`. |
| `TELEGRAM_BOT_TOKEN` | Token bot Telegram lo. |
| `TELEGRAM_CHAT_ID` | ID chat Telegram lo (angka positif — ini juga harus sama dengan `telegram.authorized_user_id` di `settings.json`). |

- Kalau salah satu kosong, aplikasi tetap jalan buat hal yang nggak butuh itu, tapi
  `doctor` bakal bilang belum siap dan generate bakal ke-pause.
- `TELEGRAM_CHAT_ID` harus angka positif. Token cuma boleh huruf/angka, `:`, `_`, `-`.

### `config/settings.json` — semua field, satu-satu

File ini sudah ada di repo dengan default yang jalan. Baca tiap field sebelum diubah —
validasinya ketat: nilai di luar aturan bikin aplikasi nolak start dengan
`ConfigInvalid` (exit 2).

```json
{
  "schema_version": 1,
  "provider": { "name": "coarena", "model": "gpt-6-luna", "metadata_cache_seconds": 900 },
  "market": { "symbols": ["BTCUSDT", "ETHUSDT", "SOLUSDT"] },
  "timezone": { "offset_minutes": 420, "label": "WIB" },
  "schedule": {
    "market_short": [{ "hour": 9, "minute": 0 }, { "hour": 17, "minute": 0 }],
    "market_article": { "weekday": "saturday", "time": { "hour": 10, "minute": 0 } }
  },
  "generation": {
    "model_spacing_seconds": 6,
    "daily_attempt_cap": 8,
    "short_output_tokens": 4096,
    "article_output_tokens": 8192,
    "input_max_bytes": 24576,
    "undecided_draft_cap": 20,
    "unstarted_job_cap": 100
  },
  "http": {
    "connect_timeout_seconds": 5,
    "metadata_timeout_seconds": 15,
    "completion_timeout_seconds": 180,
    "market_timeout_seconds": 15,
    "telegram_send_timeout_seconds": 10,
    "telegram_setup_timeout_seconds": 15,
    "telegram_poll_timeout_seconds": 60,
    "market_max_bytes": 1048576,
    "completion_max_bytes": 2097152,
    "telegram_updates_max_bytes": 2097152,
    "model_content_max_bytes": 65536
  },
  "opportunities": { "file": "inputs/opportunities.json", "max_bytes": 131072, "max_entries": 100 },
  "storage": { "directory": "state", "soft_max_bytes": 1073741824, "pause_percent": 80 },
  "telegram": { "authorized_user_id": null }
}
```

- `schema_version` — harus `1`. Jangan diubah.
- `provider` — harus `coarena` + `gpt-6-luna`, cache metadata 900 detik. Jangan ganti
  model tanpa diskusi — validator dan budget dihitung buat Luna.
- `market.symbols` — 1 sampai 10 simbol, semuanya huruf besar + angka, semuanya
  berakhiran `USDT`, tanpa duplikat. Default: BTC, ETH, SOL.
- `timezone` — harus `offset_minutes: 420` dengan label `WIB` (UTC+07:00). Terkunci di v1.
- `schedule` — jam-jam generate otomatis. Default: short post pasar jam 09:00 dan
  17:00 WIB, artikel pasar Sabtu 10:00 WIB. Jam 0–23, menit 0–59, tanpa duplikat.
  Ubah jadwal yang sudah ada lewat `sq schedule set`, bukan cuma edit JSON
  (jadwal tersimpan di database).
- `generation` — `model_spacing_seconds` 6–3600 (jeda antar request model, default 6);
  `daily_attempt_cap` 1–8 (maksimal request model per hari UTC, default 8, termasuk
  repair dan percobaan gagal); `short_output_tokens` / `article_output_tokens`
  1–65536; `input_max_bytes` 1–24576; `undecided_draft_cap` 1–20 (draf belum diputuskan);
  `unstarted_job_cap` 1–100 (job belum selesai).
- `http` — timeout dan batas ukuran respons per layanan. `connect_timeout_seconds`
  1–5; tiap timeout layanan harus >= connect timeout dan <= batasnya (metadata 15,
  completion 180, market 15, Telegram send 10, setup 15, poll 60). Jangan utak-atik
  kalau nggak ada alasan.
- `opportunities` — file katalog peluang (`inputs/opportunities.json`), maksimal
  131.072 byte dan 100 entri. File bawaan kosong — aplikasi nggak nyari peluang sendiri.
- `storage` — `directory` (default `state`, nggak boleh kosong, nggak boleh mengandung
  byte NUL); `soft_max_bytes` 1 MB–1 GB (default 1 GiB); `pause_percent` 1–80
  (default 80 — kalau database + WAL nyentuh 80% dari soft max, generate ke-pause).
- `telegram.authorized_user_id` — default `null` (belum diisi). **Isi dengan ID user
  Telegram lo (angka positif, sama dengan `TELEGRAM_CHAT_ID`).** Tanpa ini, balasan
  review dari Telegram nggak akan diterima — cuma user ini yang boleh approve/reject/edit.

### `init` terus `doctor`

```sh
sq init
sq doctor
```

- `init` bikin database privat di `state/` dan jadwal awal. Konfigurasi yang sudah ada
  dipertahankan — aman dijalanin ulang.
- `doctor` ngecek tanpa generate apa pun (nol budget model): settings valid, secret
  ada atau nggak (nilainya di-redact, cuma dibilang ada/tidak), storage (skema,
  checksum migrasi, integritas database), Telegram (token + chat ID ada atau nggak,
  dan apakah identitas tersimpan cocok), provider (apakah metadata free/eligibility
  yang tersimpan masih fresh).
- `doctor` **tidak** nelpon Telegram secara live. "Live reachability" yang dilaporin
  itu dari hasil poll/send yang tersimpan sebelumnya — jadi setelah instalasi fresh,
  status Telegram bakal "unverified" sampai `sq run` pertama kali berhasil setup.
  Itu normal.

### Exit code — artinya

| Code | Arti | Yang dilakukan |
|---|---|---|
| 0 | Sukses | — |
| 2 | Config/secret salah (`ConfigInvalid`, `SecretMissing`, `SecretInvalid`) | Benerin `settings.json` / `.env`, cek pesan error-nya |
| 3 | Belum siap / error lain (`NotReady` dll.) | Baca output `doctor`, beresin prasyarat yang disebut |
| 4 | `VersionConflict` | Ada perubahan bersamaan (dua proses nulis) — ulang perintahnya |

- `doctor` keluar bukan 0 kalau ada prasyarat yang masih ke-block — itu fitur, bukan
  bug. Baca baris-barisnya satu-satu; tiap baris bilang apa yang kurang.
- Kalau `doctor` bilang `Provider: ... unverified`, generate ke-pause sampai prasyarat
  live provider lolos (free eligibility + kuota terkonfirmasi). Jangan paksa.

## 5. Ngetes instalasi tanpa bakar budget model

Perintah-perintah ini aman dan offline (nol request model):

```sh
sq init
sq doctor
sq queue
sq show 1
sq metrics
sq export 1
sq audit export --file state/audit.jsonl
```

- `queue` / `show` / `metrics` / `export` cuma baca state yang tersimpan.
- `audit export` nulis audit trail privat ke file JSONL.
- **Dry-run contoh tanpa kunci:** repo bawa contoh batch di `examples/dry_run.rs`
  yang pakai pipeline, renderer, dan validator beneran — tapi dengan provider scripted
  (bukan Luna live) dan tanpa baca `.env`, jadi nol budget:

```sh
cargo run --locked --example dry_run -- --trial
```

`--trial` nge-print satu draf pasar lengkap + laporan validasinya tanpa nulis apa pun.
Tanpa `--trial`, batch nulis 33 record + `SUMMARY.md` ke `examples/dry-run/`
(hasil contohnya sudah ada di situ). Batch ini sengaja nggak pakai controller dan
nggak pakai cap harian 8 — tiap draf pakai budget test sendiri.

- **Cek konektivitas Telegram tanpa kirim draf:** nggak ada perintah khusus buat itu.
  Yang ada: `doctor` (cek presence + identitas tersimpan, tanpa live call) dan setup
  live pertama saat `sq run` jalan — setup itu cuma manggil `getMe`, `getChat`, dan
  `getWebhookInfo` (read-only, dicek di `src/telegram/client.rs`). Belum ada perintah
  yang kirim draf percobaan — dan memang jangan ada; draf pertama yang beneran
  di-review itu tesnya.

## 6. Upgrade — habis pull kode baru

```sh
git pull
cargo build --locked --bin sq-alpha
sq doctor
```

- Database di-migrasi otomatis pas aplikasi start. Migrasi itu **bernomor, transaksional,
  dan ber-checksum**: tiap migrasi dicatat di tabel `schema_migrations` (versi +
  checksum) dan `PRAGMA user_version` — dicek di `src/storage/migrations.rs`.
- **Sebelum migrasi jalan, aplikasi otomatis bikin backup pre-migration**
  (`src/storage/sqlite.rs`, waktu storage dibuka). Backup itu disimpan 1 copy
  (retensi pre-migration: 1 — lihat `systemd-and-backups.md`).
- Kalau migrasi gagal: **jangan hapus `state/`**. Baca pesan error-nya, lalu restore
  dari backup pre-migration pakai `sq restore --file state/backups/<file>.sqlite3`
  (urutan lengkap di `systemd-and-backups.md`).
- Rollback = restore dari backup. Nggak ada `downgrade` migrasi — backup itu jalannya.
- Habis upgrade, jalanin `sq doctor` sekali buat mastiin skema + checksum lolos.

## 7. Uninstall / bersih-bersih

1. **Berhentiin dulu controller-nya.** Kalau `sq run` lagi jalan (atau service systemd
   aktif), stop dulu. Jangan hapus `state/` selagi ada proses yang megang database —
   ada lock (`AlreadyRunning`) dan file WAL yang bisa rusak.
2. Simpan dulu yang mau disimpan: copy `state/backups/` ke tempat lain
   (backup `.sqlite3` + `.json` receipt-nya), dan salin `.env` + `config/settings.json`
   ke tempat aman kalau mau pasang lagi nanti.
3. Hapus folder repo (`x/`) — itu sekaligus hapus `state/`, `target/`, dan `.env`.
   Kalau cuma mau reset data tapi simpan kode: hapus `state/` saja, lalu `sq init` lagi.
4. Yang **jangan** dihapus selagi controller jalan: `state/sq-alpha.sqlite3`,
   `state/sq-alpha.sqlite3-wal`, `state/sq-alpha.sqlite3-shm`, `state/backups/`.
5. Registry cargo (`~/.cargo`) dan toolchain Rust itu punya sistem, bukan punya
   aplikasi ini — biarin aja kecuali lo memang mau uninstall Rust sekalian.

## 8. Kalau mentok

- `sq doctor` dulu — baris-barisnya bilang apa yang kurang.
- `sq audit export --file state/audit.jsonl` — jejak audit buat dibaca.
- Log JSON ada di stderr — lihat `systemd-and-backups.md` bagian log.
- Prosedur darurat lengkap (restore, kill, recovery): `recovery-playbook.md`.
- Daftar perintah harian: `operator-runbook.md` dan `quick-reference.md`.
