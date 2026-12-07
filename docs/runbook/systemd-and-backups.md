# Jalan sebagai service + backup (systemd & backup)

> Panduan buat zyel — nol Rust, bahasa santai, istilah teknis tetap Inggris.
> Dokumen ini soal **jalanin `sq run` terus-menerus sebagai service** dan **jaga backup**.
> Instalasi awal ada di `installation.md`, pemakaian harian di `../README.md`, darurat
> di `recovery-playbook.md`. Kalau beda sama kode, kode yang menang.

## 1. Jalan sebagai service (systemd)

`sq run` tanpa `--once` itu loop panjang: controller jalan terus, ngecek jadwal, generate
kalau waktunya tiba, kirim draf ke Telegram, dan ngelakuin maintenance tiap 60 detik
(`src/app/controller.rs`: maintenance dicek tiap `last_maintenance >= 60000` ms).
Buat jalanin itu 24 jam, bungkus pakai systemd.

### Unit file — lengkap, ada komentar per baris

Simpan sebagai `/etc/systemd/system/sq-alpha.service` (butuh `sudo`). **Sesuaikan
bagian yang ditandai ADAPT** — path dan username di bawah ini contoh dari VM ini.

```ini
# sq-alpha — SQ-Alpha 2.0, X post engine (Rust). Draf ke Telegram, review manual.
[Unit]
Description=SQ-Alpha 2.0 X post engine
After=network-online.target
Wants=network-online.target

[Service]
# ADAPT: user dan group yang punya repo + state/. Jangan jalanin sebagai root
# kalau nggak perlu.
User=hatch
Group=hatch

# ADAPT: folder repo lo. --project-dir ngasih tahu binary di mana settings,
# .env, dan state/ tinggal.
WorkingDirectory=/home/hatch/workspace/x
ExecStart=/home/hatch/workspace/x/target/debug/sq-alpha --project-dir /home/hatch/workspace/x run

# ADAPT: binary di atas itu hasil `cargo build --locked --bin sq-alpha` (debug).
# Kalau lo build release, ganti ke target/release/sq-alpha.
# `run` tanpa --once = loop panjang. JANGAN pakai --once di service — --once
# cuma sekali jalan terus berhenti (buat tes, lihat installation.md).

# Kalau proses mati (crash), systemd nyalain lagi setelah 10 detik.
Restart=on-failure
RestartSec=10

# ADAPT: batasi restart biar nggak looping gila kalau confignya salah.
# Kalau service gagal start 5x dalam 10 menit, systemd berhenti nyoba —
# itu tanda lo harus baca log, bukan restart terus.
StartLimitBurst=5
StartLimitIntervalSec=600

# Log JSON aplikasi keluar ke stderr — systemd nangkep ke journal.
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
```

Yang **terverifikasi dari CLI beneran** (`src/app/commands.rs`): perintah `run`,
flag `--once`, dan flag global `--project-dir`. Yang **praktik systemd standar
dan harus lo sesuaikan**: `User`/`Group`, semua path, `RestartSec`, `StartLimit*`,
dan tujuan log. Jangan copy-paste buta — cek path lo dulu.

Perintah service:

```sh
sudo systemctl daemon-reload
sudo systemctl enable sq-alpha        # nyala otomatis habis reboot
sudo systemctl start sq-alpha
sudo systemctl status sq-alpha        # cek jalan atau nggak
sudo systemctl stop sq-alpha          # berhentiin (buat maintenance/backup manual)
sudo systemctl restart sq-alpha       # habis ganti settings/.env
```

- **Habis ganti `settings.json` atau `.env`, restart service.** Aplikasi baca config
  pas start; perubahan nggak di-pickup otomatis.
- **Berhentiin service dulu sebelum backup manual / restore / hapus `state/`.**
  Controller yang jalan megang lock database (`AlreadyRunning`) — perintah lain yang
  butuh nulis bakal ditolak selagi service hidup.
- Kalau service crash loop: `systemctl status` + baca log (bagian 2). Jangan
  `restart` berkali-kali tanpa baca penyebabnya.

### `.env` di service — gimana secret kebaca

Aplikasi baca `.env` dari direktori project (`--project-dir`). Jadi selama `.env` ada
di folder repo dan dibaca sama user service, `ExecStart` di atas sudah cukup — nggak
perlu `EnvironmentFile=` tambahan.

- Kalau lo simpan secret di tempat lain, tambahin `EnvironmentFile=/path/ke/.env`
  di `[Service]` — itu praktik systemd standar, dan pastikan file-nya cuma bisa
  dibaca user service (`chmod 600`, pemiliknya user service).
- Jangan taruh secret langsung di unit file (`Environment=TELEGRAM_BOT_TOKEN=...`).
  Unit file kebaca semua user di mesin.

## 2. Log

### Ke mana log pergi

Aplikasi nulis **structured JSON ke stderr** (`src/observability.rs`, `init_json`:
`tracing_subscriber` format JSON, writer stderr, level maksimal INFO, `target` mati).
Di service, stderr masuk ke journal (`StandardError=journal`). Kalau jalanin manual
di terminal, log JSON-nya muncul di terminal (stderr) — pisahin dari output perintah
yang ke stdout.

### Satu baris log, dibedah field-nya

Bentuk tiap baris (ilustrasi bentuk — bukan baris yang disalin dari log asli):

```json
{"timestamp":"2026-12-07T16:00:00.123456Z","level":"INFO","message":"draft validated","job_id":12,"outcome":"pass"}
```

- `timestamp` — waktu UTC, format RFC 3339.
- `level` — `INFO` ke atas yang dicatat (DEBUG nggak keluar karena max level INFO).
- `message` — kalimat singkat kejadiannya.
- Field tambahan (kayak `job_id`, `outcome`) — konteks kejadian itu; beda-beda per
  event. Nggak ada field `target` — sengaja dimatiin di `init_json`.
- Satu baris = satu event. Cari event pakai `grep` / `journalctl` seperti biasa.

### Baca log live + cari masalah

```sh
# Ikutin log service secara live
sudo journalctl -u sq-alpha -f

# Log 1 jam terakhir
sudo journalctl -u sq-alpha --since "1 hour ago"

# Cuma error
sudo journalctl -u sq-alpha -p err --since "1 day ago"
```

- Rotasi log diurus journald (praktik systemd standar) — bukan oleh aplikasi.
  Kalau jalanin manual tanpa systemd dan mau simpan log ke file:
  `sq run 2>> /path/ke/sq-alpha.log` (stderr di-append), terus atur `logrotate`
  buat file itu — juga praktik standar, bukan fitur aplikasi.
- Yang dicari pas ada masalah: baris `level: ERROR` terakhir, terus `job_id` /
  `draft_id` di baris itu — pakai ID itu buat `sq show <id>` dan
  `sq audit export --file state/audit.jsonl`.

## 3. Backup — apa, kapan, dan gimana restore-nya

### Backup otomatis harian — 00:15 UTC (terverifikasi)

Controller bikin backup harian sendiri. Waktunya **terverifikasi di kode**
(`src/app/controller.rs`: due dihitung dari `and_hms_opt(0, 15, 0)` UTC):

- Tiap maintenance (tiap 60 detik), controller ngecek apakah sudah lewat 00:15 UTC
  hari ini dan apakah backup hari ini sudah dibuat. Kalau belum, backup di-jadwalkan
  (`backup_due`) dan dijalankan.
- **Due-based, bukan cron.** Kalau service mati pas 00:15 UTC, backup jalan begitu
  service hidup lagi dan maintenance pertama ngecek — bukan "hangus" dan bukan
  "dijadwalin ulang ke besok". Tapi kalau service mati seharian penuh, ya nggak ada
  backup hari itu. Service harus hidup.
- Backup gagal dicoba ulang maksimal 2 kali (`backup_attempts >= 2` berhenti nyoba
  hari itu — dicek di `dispatch_backup`).

### Isi backup + retensi (terverifikasi)

- Satu backup = **salinan file database** `state/sq-alpha.sqlite3` ke
  `state/backups/{kind}-{waktu}-{hex4}.sqlite3`, plus receipt `.json` di sebelahnya
  (isi: `schema_version`, checksum SHA-256, waktu mulai/selesai) —
  `src/storage/backup.rs`, fungsi `create()`.
- Retensi (`retain()`): **daily 7** (tujuh backup harian terbaru disimpan, yang lebih
  lama dihapus bareng receipt-nya), **pre-migration 1** (satu backup sebelum migrasi).
  Backup `manual` dan `incident` **tidak** dihapus otomatis — bersihin manual kalau
  sudah nggak perlu.
- Backup pre-migration dibuat otomatis tiap kali storage dibuka dan ada migrasi yang
  harus jalan (`src/storage/sqlite.rs`) — jadi sebelum skema database berubah, selalu
  ada jalan pulang satu langkah.
- Yang **tidak** ikut ke backup: `.env`, `config/settings.json`,
  `inputs/opportunities.json` — file-file itu tinggal di luar `state/`. Backup cuma
  nyalin database. Salin ketiga file itu secara terpisah kalau mau cadangan lengkap.

### Backup manual — perintah persis

```sh
# Service HARUS berhenti dulu (atau controller tidak jalan)
sudo systemctl stop sq-alpha
sq backup
sudo systemctl start sq-alpha
```

- `sq backup` nggak pakai argumen. Output sukses persis:
  `Backup verified: <path file> (schema <N>, SHA-256 <checksum>).`
  (dicek di `src/app/commands.rs`).
- "Verified" di sini beneran verifikasi, bukan sekadar tulisan: `backup::verify()`
  ngecek mode file 0600, checksum SHA-256 cocok sama receipt, versi migrasi cocok,
  dan integritas SQLite lolos. Kalau salah satu gagal, perintahnya error — jangan
  anggap backup itu ada.
- Backup manual disimpan di `state/backups/manual-<waktu>-<hex4>.sqlite3` + receipt
  `.json`. Karena `manual` nggak kena retensi otomatis, hapus sendiri kalau sudah
  nggak perlu.

### Restore — urutan persis + konsekuensinya

```sh
# 1. Berhentiin service (wajib — restore nulis database)
sudo systemctl stop sq-alpha

# 2. Restore dari file backup (path lengkap ke file .sqlite3-nya)
sq restore --file state/backups/daily-1765123456789-ab12.sqlite3

# 3. Lihat apa yang butuh rekonsiliasi, beresin satu-satu
sq generation reconcile
#    --confirm-sent <id> | --confirm-unsent <id> | --requeue <id> | --discard <id>
#    (satu flag per item; ulang per item sampai habis)

# 4. Baru buka pause-nya (ditolak selama masih ada item rekonsiliasi)
sq generation resume

# 5. Cek + nyalain lagi
sq doctor
sudo systemctl start sq-alpha
```

Konsekuensi restore — ini penting, jangan di-skip (`src/storage/backup.rs`, `restore()`):

- **Review namespace di-rotate** (16 hex baru dari `random_hex(8)`). Artinya: balasan
  Telegram yang nyangkut ke review lama nggak bakal nyangkut ke draf hasil restore.
  Draf yang sudah di-share sebelum backup harus di-review ulang dari awal.
- **Generate ke-pause** (`generation_paused=1`, `pause_reason='restore_reconciliation'`).
  Sengaja — biar lo beresin dulu apa yang terjadi selama jeda backup.
- **Semua draf ditandai `reconciliation_required=1`** dan lifecycle-nya jadi `blocked`
  (kecuali yang sudah `shared_reported`, itu tetap). Pengiriman outbox yang belum
  pasti jadi `uncertain`.
- **Perintah yang masuk setelah backup dibuat dicatat sebagai item rekonsiliasi** —
  bukan di-apply otomatis. `--requeue` masukin lagi dengan request ID asli (efeknya
  tepat sekali), `--discard` buang. Dua-duanya tercatat di audit.
- **Cap harian model (8 POST) TIDAK ke-reset.** Pemakaian model hari itu yang sudah
  terjadi sebelum restore tetap dihitung (perbaikan D08) — restore nggak bisa dipakai
  buat ngakalin cap.
- Database lama sebelum restore disimpan sebagai file incident di `state/backups/`
  (nama `incident-<waktu>-<hex4>`), jadi masih bisa balik lagi kalau restore-nya salah.

### Copy backup keluar mesin

- Rekomendasi (bukan aturan kode): copy isi `state/backups/` ke tempat lain
  (laptop lo, drive lain) **seminggu sekali** — bareng salinan `.env` dan
  `config/settings.json` (disimpan terpisah dan aman, bukan bareng backup yang
  dishare ke mana-mana).
- Backup database berisi draf + audit trail privat lo. Jangan upload ke tempat publik.

## 4. Latihan darurat bulanan (drill)

Sekali sebulan, latihan restore biar pas beneran darurat lo nggak bingung. **Pakai
direktori temp — jangan pernah restore ke state live.**

```sh
# 1. Backup manual dari state live (service stop dulu)
sudo systemctl stop sq-alpha
sq backup
sudo systemctl start sq-alpha

# 2. Salin project ke temp (tanpa state live — pakai backup-nya aja)
rm -rf /tmp/sq-drill
mkdir -p /tmp/sq-drill
cp -r /home/hatch/workspace/x/config /tmp/sq-drill/
cp /home/hatch/workspace/x/.env.example /tmp/sq-drill/.env.example
# .env ASLI jangan di-copy ke temp kalau nggak perlu — drill nggak butuh secret live.
# Kalau butuh, pakai .env berisi placeholder dan terima doctor akan bilang belum siap.

# 3. Restore backup tadi ke state temp
sq --project-dir /tmp/sq-drill restore --file /home/hatch/workspace/x/state/backups/manual-<waktu>-<hex4>.sqlite3

# 4. Verifikasi di temp: doctor + queue harus kebaca, tanpa kirim apa pun
sq --project-dir /tmp/sq-drill doctor
sq --project-dir /tmp/sq-drill queue

# 5. Buang temp-nya
rm -rf /tmp/sq-drill
```

- Drill sukses = restore jalan, `doctor` kebaca (boleh bilang belum siap soal
  secret — itu wajar di temp), `queue` nampilin isi hasil restore.
- Kalau drill gagal: jangan panik — state live lo nggak kesentuh. Baca error-nya,
  cek file backup-nya masih ada dan receipt `.json`-nya cocok, ulang dari langkah 1.
- Catat tanggal drill + hasilnya (di catatan lo sendiri) biar ketahuan kalau sudah
  lama nggak latihan.
