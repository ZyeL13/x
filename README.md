# x-alpha — panduan operator

x-alpha punya dua mesin. **Research** mencari dan mengecek topik nyata yang lagi jalan: Reddit, berita RSS, tren X yang lo masukkan sendiri, observasi sehari-hari, data market Binance, dan peluang yang lo verifikasi. **Persona** (model) menulis 5–8 kandidat post pendek berbahasa Inggris dengan suara kultivator kuno Zyel, memberi skor, lalu memilih yang terbaik.
Alurnya: research → candidates → Telegram review → lo sendiri yang copy ke X. Aplikasi tidak pernah posting ke X, tidak punya klien X, dan tidak scraping x.com.
Satu siklus jalan otomatis tiap hari pukul **09:00 WIB**, atau kapan pun lewat `research cycle`. Article diparkir: kodenya tetap ada, tidak pernah dijadwalkan, dan draft Article manual diblokir; draft Article lama tetap bisa direview dan diedit.

## 1. Siapkan akses

| Yang dibutuhkan | Cara dapatnya | Taruh di mana |
| --- | --- | --- |
| Telegram bot token, kunci akses bot | Buka akun resmi `@BotFather` di Telegram, kirim `/newbot`, ikuti instruksinya, simpan token bot. | `.env`: `TELEGRAM_BOT_TOKEN` |
| Chat ID pribadi lo | Buka `@userinfobot`, tekan Start, ambil angka `Id` akun sendiri. Buka juga bot buatan lo dan tekan Start. | `.env`: `TELEGRAM_CHAT_ID` |
| API key model | Provider dipilih di `config/settings.json` (`provider.name`): `coarena` (model `gpt-6-luna`, key dari dashboard [coarena.ai](https://coarena.ai)) atau `inferway` (Qwen4, dengan batas token harian lokal). | `.env`: `COARENA_API_KEY` atau key Inferway sesuai provider |

Buat `/home/hatch/workspace/x/.env` sendiri lewat editor, mengikuti `.env.example`.
Ganti semua placeholder di bawah; chat ID harus angka positif, bukan username atau ID grup.

```dotenv
COARENA_API_KEY=<api-key-disini>
TELEGRAM_BOT_TOKEN=<token-disini>
TELEGRAM_CHAT_ID=<id-angka-positif-disini>
```

Di `config/settings.json`, ganti `telegram.authorized_user_id` dari `null` menjadi **angka yang sama** dengan chat ID, tanpa tanda kutip.
Ini membatasi review ke akun pribadi lo. Setelah mengubah konfigurasi atau `.env`, hentikan `run` dengan Ctrl+C, tunggu selesai, lalu jalankan lagi.
Nilai environment yang sudah ada di terminal mengalahkan isi `.env`, termasuk nilai kosong yang bisa bikin konfigurasi gagal.

| Kalau belum lengkap | Yang masih bisa dipakai | Yang tertahan |
| --- | --- | --- |
| Coarena key hilang/kosong | Perintah lokal, antre perintah, review/edit lokal yang memenuhi syarat, dan pemrosesan hasil model yang sudah tersimpan. | Generate baru, termasuk pekerjaan regenerate/retry, menunggu key dan pemeriksaan layanan model. |
| Token atau chat ID Telegram hilang, atau ID otorisasi tidak cocok | Generate dan perintah lokal tetap bisa diproses. | Pengiriman dan review lewat Telegram; approve juga membutuhkan paket review terkirim lengkap. |

Setelah `init`, `queue`, `show`, `export`, `metrics`, `audit export`, `backup`, dan `restore` bekerja lokal tanpa key integrasi, selama state valid.
`doctor` tetap bisa dijalankan, tetapi keluar dengan kode 3 bila integrasi belum siap.
Jatah gratis Coarena bergantung akun dan dicek langsung; aplikasi mensyaratkan kelayakan gratis tanpa saldo kredit berbayar. Harga katalog nol saja tidak cukup.

## 2. Setup pertama

Buka terminal di `/home/hatch/workspace/x`. Build butuh Rust 1.100.1 dan C compiler untuk SQLite bawaan.
Cargo itu alat build Rust; setelah selesai, operasional memakai binary hasil build.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME=/home/hatch/workspace/x-build/cargo
export CARGO_TARGET_DIR=/home/hatch/workspace/x-build/target-c
export TMPDIR=/home/hatch/workspace/x-build/tmp-c
mkdir -p "$CARGO_TARGET_DIR" "$TMPDIR"
$HOME/.cargo/bin/cargo build --locked --bin x-alpha
```

Di semua contoh berikut, `sq` adalah shortcut shell ke binary dengan direktori project tetap. Definisikan lagi di setiap terminal baru:

```sh
sq() { /home/hatch/workspace/x-build/target-c/debug/x-alpha --project-dir /home/hatch/workspace/x "$@"; }
sq --help
sq init
sq doctor
```

`init` membuat database privat di `state/` dan jadwal awal; konfigurasi yang sudah ada dipertahankan.
`doctor` mengecek settings, storage, keberadaan akses, dan hasil pemeriksaan integrasi yang sudah tersimpan; tidak membuat draft atau menjalankan pemeriksaan jaringan baru.
Pesan `unverified` pada setup awal wajar: jalankan `run`, biarkan pemeriksaan integrasi selesai, lalu ulangi `doctor` di terminal lain.
Opsi global `--settings` dan `--env-file` memilih file eksplisit; path relatif mengikuti `--project-dir`.

## 3. Pemakaian harian

Terminal pertama, biarkan proses utama ini hidup untuk mengerjakan antrean, jadwal, dan review Telegram:

```sh
sq run
```

Terminal kedua, setelah mendefinisikan shortcut `sq`, pakai perintah sesuai kebutuhan:

```sh
sq doctor
sq research cycle
sq queue
sq show 1
sq analytics
```

Job adalah pekerjaan di antrean; draft adalah hasilnya; revision adalah nomor versi teks.
Angka `1` di panduan hanya contoh: gunakan draft ID dan revision dari kartu Telegram atau audit. Job ID yang dicetak `queue` berbeda dari draft ID.
`show` menampilkan revision, teks, sumber, dan status draft tersimpan. `queue` menampilkan tahap job, waktu tunggu, pause, serta blocker (penyebab pekerjaan tertahan).
Perintah perubahan masuk antrean dulu: `Command ...: pending` dan exit 0 berarti diterima. Hasil akhir dicek lagi lewat `show` dan audit, atau `queue` untuk tahap job.
Untuk mengulang submit yang sama tanpa membuat permintaan baru, gunakan `--request-id` yang sama; permintaan baru harus memakai ID baru.

Kalau proses utama sedang berhenti, lo bisa memproses pekerjaan yang sudah jatuh tempo sekali jalan:

```sh
sq run --once
```

Jalankan hanya saat `run` lain sudah berhenti. Mode ini tidak membuat slot jadwal berulang atau menunggu retry/pemeriksaan yang waktunya masih di depan.
Pesan `No immediately executable work remains. Future backoff and blocked delivery work remain queued.` berarti masih mungkin ada antrean tertahan; cek `queue`.

Default saat `init` di database baru: satu siklus research pukul 09:00 WIB; pair BTCUSDT, ETHUSDT, SOLUSDT.
Siklus menghasilkan brief terverifikasi, kandidat Persona, lalu satu draft terbaik untuk review. Semua waktu jadwal tetap WIB (UTC+07:00), sementara pencatatan waktu dan batas harian lokal memakai UTC.
Lihat jadwal, lalu pilih perubahan yang dibutuhkan:

```sh
sq schedule list
sq schedule set research-cycle --kind research_cycle --format short --lane market --hour 9 --minute 0
sq schedule disable research-cycle
```

**Migrasi jadwal untuk database lama (deploy):** database yang sudah ada tidak otomatis berubah. Slot lama (`market-short-1`, `market-short-2`, `market-article`) tetap bisa membuat job legacy sampai dimatikan. Setelah deploy binary baru, jalankan sekali:

```sh
sq schedule disable market-short-1
sq schedule disable market-short-2
sq schedule disable market-article
sq schedule set research-cycle --kind research_cycle --format short --lane market --hour 9 --minute 0
sq schedule list
```

Settings lama tetap bisa dibaca: `market_short`/`market_article` boleh tetap ada di JSON, tapi diabaikan untuk seeding selama `schedule.research_cycle` ada. Grup `research` dan `persona` di settings punya default semua, jadi file lama tetap valid; restart `run` setelah mengubah settings.

Jadwal disimpan di database; ubah jadwal yang sudah ada lewat `schedule set`, bukan hanya mengedit JSON.
`sq generation pause` menghentikan generate baru sambil tetap memproses review/pengiriman yang memenuhi syarat; `sq generation resume` membuka pause setelah penyebabnya dibereskan.
Batas lokal: maksimal 8 request model per hari UTC, termasuk repair (perbaikan otomatis) dan percobaan gagal; maksimal 20 draft belum diputuskan dan 100 job yang belum selesai (di tahap apa pun yang belum tuntas).

## 4. Input manual: tren X, observasi, peluang

Research tidak bisa mengambil x.com (login-gated, dan aplikasi memang tidak scraping). Tren X masuk lewat file yang lo attested sendiri. Contoh format ada di `inputs/trends.example.json` — semua entrinya bertanda **EXAMPLE** dan tidak boleh dipasang sebagai tren asli. Buat file tren asli, lalu pasang dengan validasi ketat (file rusak ditolak seluruhnya, intake lama tidak berubah):

```sh
sq research import --file inputs/trends-saya.json
```

Formatnya: root `schema_version: 1` dan array `trends`; tiap entri butuh `url` HTTPS, `topic`, `what_happened`, `published_at` RFC3339, dan `attested_by`; `why_it_matters` dan `note` opsional. Kalau `inputs/trends.json` tidak ada, itu berarti nol kandidat tren — memang begitu desainnya, bukan error.

Observasi sehari-hari bisa ditambah lewat CLI (tercatat `attested_by: zyel-cli`) atau file `inputs/observations.json` (contoh: `inputs/observations.example.json`, juga bertanda EXAMPLE):

```sh
sq research observe --text "Scanner gudang bunyi sendiri lagi"
sq research show cycle-1735689600000
```

`research show <cycle-id>` menampilkan radar, brief, penolakan, dan error sumber dari satu siklus. Cycle ID terlihat di `queue`/audit, formatnya `cycle-<milidetik>`.

### Peluang yang sudah dicek

`inputs/opportunities.json` bawaan masih kosong. Isi daftar dari sumber resmi; aplikasi tidak mencari peluang, membuka URL, mengecek kontrak, atau mint otomatis.
Root JSON berisi `schema_version: 1` dan array `opportunities`. Setiap entri butuh ID unik, project, `kind` (`airdrop`/`free_mint`), `what_is_free`, dan `costs` (`fully_free`/`gas_only`).
Isi juga `official_url`, `verification_url`, `verified_at`, `verified_by`, serta `deadline` dan `supply`; keduanya boleh `null` bila tidak diketahui. Supply yang diketahui ditulis sebagai string angka.
Timestamp memakai RFC3339, yaitu tanggal/jam dengan zona waktu seperti `YYYY-MM-DDTHH:MM:SS+07:00`; verifikasi harus masih dalam 24 jam terakhir untuk generate/review. Gas-only tetap menyebut pengguna membayar gas.
Detail format dan batas input ada di [kontrak file peluang](docs/ARCHITECTURE.md#53-verified-opportunity-file).

Simpan file lengkap, cek, lalu antrekan import:

```sh
sq opportunities check --file inputs/opportunities.json
sq opportunities import --file inputs/opportunities.json
```

`check` tidak mengubah katalog. `import` mengganti seluruh katalog setelah diproses oleh `run`; ID yang hilang dari file ikut dicabut.
File invalid ditolak seluruhnya. Import tidak otomatis membuat draft; peluang aktif masuk ke siklus research berikutnya sebagai brief, dan URL resminya ditempel renderer di akhir post.

Perintah draft manual lama sudah pensiun: `draft --format short ...` menolak dengan pesan yang menunjuk ke `research cycle`, dan `draft --format article ...` menolak karena Article diparkir.

## 5. Review, edit, dan copy ke X

Di Telegram, kartu review draft Persona menampilkan baris radar (topik + sumber), alasan verdict, kategori/skor/kandidat alternatif, dan baris peringatan repetisi kalau ada (peringatan itu saran saja, tidak memblokir). Baca kartu, teksnya, dan checklist pada pesan terakhir.
Pesan terakhir (controls) punya tombol: **Approve (Siap disalin)**, **Reject (Tolak)**, **Edit (Revisi)**, **Regenerate**, dan kalau kandidatnya lebih dari satu, navigasi kandidat `◀ Prev` / posisi seperti `3/8 · c3` / `Next ▶`. Prev/Next hanya menampilkan kandidat lain beserta skornya, tidak mengubah apa-apa; saat kandidat alternatif yang tampil, tombol Approve berganti jadi **Promote** untuk menaikkan kandidat itu jadi revision baru. Approve hanya muncul saat teks yang tampil adalah revision aktif, dan artinya lo menyetujui checklist di pesan itu.
Tombol Reject dan Edit akan meminta balasan: kirim alasan penolakan atau teks pengganti lengkap sebagai pesan biasa berikutnya (bukan reply). Prompt-nya berlaku 15 menit; batalkan dengan tombol Cancel atau `/cancel`. Teks edit tetap divalidasi seperti biasa; kalau gagal, draft tetap menunggu review dan lo bisa kirim teks perbaikan.
Setelah aksi selesai, pesan controls berubah jadi status akhir dan tombolnya hilang. Tombol di kartu lama yang sudah tidak berlaku akan ditolak dengan penjelasan singkat, tidak akan menerapkan apa-apa dua kali.
Cara lama tetap jalan: reply ke pesan bot yang sesuai dengan `approve`, `reject <alasan>`, `edit` diikuti seluruh teks pengganti, `regenerate` (membuat siklus research baru), atau `promote <candidate-id>`.
Perintah bot lain (hanya dari akun lo di chat pribadi itu): `/status` untuk ringkasan controller, provider, budget hari ini, antrean, dan jadwal siklus berikutnya; `/queue` untuk daftar draft yang menunggu review beserta umurnya; `/cycle` untuk menjalankan satu siklus research manual sekarang — kalau ada siklus yang sedang jalan, budget habis, atau provider belum siap, bot menjawab alasannya dan tidak memaksa jalan; `/cancel` untuk membatalkan prompt edit/reject yang sedang menunggu. Menu perintah bot (tombol Menu di Telegram) diset otomatis oleh aplikasi setiap startup jadi empat perintah itu untuk scope default dan all-private-chats dalam bahasa none/id/en, dan daftar menu lama untuk scope grup/admin/chat lo dihapus — tidak perlu diatur manual di BotFather. Batasnya: daftar menu berbahasa lain atau untuk chat lain tidak bisa dienumerasi lewat Bot API dan mungkin masih tersisa; itu cuma memengaruhi tampilan menu di client yang persis memakai bahasa/chat tersebut, dan perintah apa pun yang ditampilkannya tidak dapat otoritas apa pun (setiap update tetap diautorisasi terpisah). Kalau penyetelan menu gagal, bot tetap jalan (menu lama mungkin tampil sementara, `/status` memberi tahu, perintah tetap bisa diketik manual, dan menu dicoba lagi dengan backoff sendiri tanpa menunda polling).
Pesan copy (teks post-nya) dikirim dengan format mono/code: tap teksnya sekali untuk menyalin persis body post tanpa header review.
Approve menyatakan: suaranya terasa seperti lo, referensi kultivasinya natural, maknanya cocok dengan sumber, bebas hype/prediksi/nasihat finansial, dan masih relevan waktunya.
Approve baru diterima setelah paket terkirim lengkap dan brief masih segar. Draft yang sudah terkirim bisa di-approve selama 4 jam sejak pengiriman selesai; lewat dari itu draft kedaluwarsa. Kalau peluang di katalog dicabut atau isinya berubah setelah draft dibuat, draft itu juga berhenti bisa di-approve walaupun 4 jamnya belum habis. Status `ready` berarti siap lo salin sendiri.
Salin body teksnya, lepaskan header review, lalu paste ke X. Setelah lo membagikannya, reply `shared` — boleh sekalian URL post-nya, misalnya `shared https://x.com/.../status/...`, supaya tercatat.

Alternatif lewat CLI, pilih **satu aksi** sesuai keputusan; gunakan revision terbaru dari `show`:

| Aksi | Contoh perintah |
| --- | --- |
| Approve / siap disalin | `sq review 1 --revision 1 --ready` |
| Tolak | `sq review 1 --revision 1 --reject --reason "Sudah tidak relevan"` |
| Edit dengan teks lengkap | `sq review 1 --revision 1 --edit "<seluruh-teks-pengganti>"` |
| Regenerate | `sq review 1 --revision 1 --regenerate` |
| Catat sudah dibagikan sendiri | `sq review 1 --revision 1 --shared --url https://x.com/contoh/status/1` |
| Naikkan kandidat alternatif | `sq promote 1 c2` |

Edit yang lebih panjang lebih enak lewat file:

```sh
sq export 1 --revision 1 --editable --file state/edit-1.txt
```

Edit `state/edit-1.txt` di editor, lalu kirim proposal revisinya:

```sh
sq edit 1 --revision 1 --file state/edit-1.txt
```

Pertahankan kalimat/paragraf fakta persis, termasuk angka, pair, unit, waktu, dan URL resmi.
Untuk Article, pertahankan struktur `#` judul, bagian `##`, dan `## Penutup` dari editable export; referensi dirakit ulang oleh aplikasi.
Edit gagal tetap tercatat dan tidak mengganti revision aktif. Edit lolos membuat revision baru yang perlu direview ulang.
Alternatif edit singkat: `sq edit 1 --revision 1 --text "<seluruh-teks-pengganti>"`.
Alternatif regenerate: `sq regenerate 1 --revision 1`; untuk draft Persona ini menjalankan siklus research baru (brief dan kandidat baru), bukan memakai bukti lama. Edit draft Persona divalidasi sebagai komentar saja (tanpa frame fakta) terhadap brief aslinya.

Kandidat alternatif yang tidak terpilih tetap tersimpan di plan. `sq promote 1 c2` memvalidasi kandidat `c2` sendiri; kalau lolos dia jadi revision aktif dengan paket baru, kalau gagal revision aktif tidak berubah. `sq analytics` menampilkan ringkasan editorial (draft dibuat, tingkat approve/reject, kategori terbit, rata-rata skor, metafora teratas, peringatan repetisi, brief vs topik terbit). Engagement tidak dicatat aplikasi dan tidak pernah dikarang.

Untuk menyimpan teks yang siap disalin beserta jejak sumber terpisah:

```sh
sq export 1 --revision 1 --file state/copy-1.txt --provenance-file state/copy-1.sources.json
```

## 6. Status dan pengiriman yang tertahan

```sh
sq queue
sq metrics
sq audit export --file state/audit.jsonl
```

`metrics` mencetak angka pemakaian dan antrean ke terminal dalam format Prometheus; `audit.jsonl` menyimpan riwayat privat, satu event per baris.
Audit membantu mencocokkan request/command ID, job ID, draft ID, hasil review, dan hasil backup. Periksa event hasilnya, bukan sekadar adanya perintah masuk.
Jika satu bagian Telegram berstatus `uncertain`, artinya aplikasi belum bisa memastikan pesan sampai. Cek chat dulu.
Kalau pesan persisnya ada, reply ke pesan itu dengan `/found <part-id>` memakai part ID dari kartu; kalau perlu kirim ulang, gunakan `sq delivery 1 --resend` dengan **part ID**, bukan draft ID.
Resend bisa menghasilkan pesan duplikat. Untuk job terminal yang penyebab gagalnya sudah dibereskan, `sq retry 1` memakai **job ID** dan membuat pekerjaan pengganti.

Exit code: `0` sukses/diterima antrean, `2` input/config invalid, `3` terhalang/gagal operasional, `4` revision conflict. Perintah yang baru diantrekan bisa ditolak belakangan.

## 7. Backup dan restore

```sh
sq backup
```

Saat aplikasi berhenti, hasil langsung mencetak `Backup verified:` beserta path. Saat `run` aktif, backup diantrekan; cek hasil `backup_result` di audit.
Simpan pasangan file `.sqlite3` **dan** `.json` dari `state/backups/`; JSON dipakai untuk memeriksa integritas saat restore. Backup database tidak menyertakan `.env`, settings, atau file input asli.
Backup harian otomatis menyimpan tujuh snapshot harian dan satu snapshot sebelum migrasi schema database.

Untuk restore, hentikan `run` dengan Ctrl+C dan tunggu selesai. Pilih backup terverifikasi dengan file JSON pasangannya, lalu ganti placeholder path ini:

```sh
sq restore --file "state/backups/<nama-backup>.sqlite3"
sq queue
```

Restore mempertahankan database lama sebagai berkas insiden, mengganti identitas review, dan menjeda generation.
Rekonsiliasi berarti mencocokkan kiriman/review setelah waktu backup agar hasil yang belum pasti tetap terlihat.
**Belum ada perintah CLI untuk menuntaskan rekonsiliasi restore.** Kalau muncul `restore_reconciliation`, integrator perlu memeriksa state; `generation resume` ditolak selama rekonsiliasi belum selesai.

## 8. Kalau mentok

- **Key hilang/kosong:** cari `Integration credentials: SECRET_MISSING.`, `Integration credentials: SECRET_INVALID.`, atau `Provider blocked: integration credentials are unavailable. Queued commands and saved candidates remain processable.` Isi variabel pada `.env`, bereskan override environment yang kosong, restart `run`, lalu cek `doctor`.
- **Telegram belum dikonfigurasi:** cari `NOT_READY: Telegram requires a bot token, private chat ID, and matching authorized_user_id in settings. Stored drafts and queued commands remain processable.` Lengkapi token, ID positif, dan ID otorisasi yang sama; tekan Start pada bot, lalu restart `run`.
- **Bot/chat bermasalah:** `PRIVATE_RECIPIENT_REQUIRED` berarti gunakan chat pribadi yang benar. `WEBHOOK_CONFLICT` berarti bot masih memakai webhook dari integrasi lain; lepas webhook lewat pengelola integrasi itu atau pakai bot khusus, lalu restart. Aplikasi tidak menghapus webhook otomatis.
- **Quota provider habis:** cari `daily_quota` pada layanan di `queue`, atau `DAILY_QUOTA_EXHAUSTED`/`DailyQuota` di audit/job. Tunggu waktu `blocked_until`/reset provider dan batas hari UTC lokal; `run` mengerjakan ulang sesuai jadwal selama job belum kedaluwarsa. Mengulang draft/restart tidak menghapus jatah yang terpakai.
- **Lock proses:** `ALREADY_RUNNING: State is already running in another controller.` Gunakan satu `run` per direktori state; sebelum `init`, `restore`, atau `run --once`, hentikan proses utama dengan rapi. Lock dilepas saat proses selesai; file `run.lock` boleh tetap ada.
- **Jam loncat:** cari `clock blocked: true` di `queue` atau `CLOCK_BLOCKED` di hasil review. Betulkan sinkronisasi jam sistem, antrekan `sq generation resume`, biarkan `run` memprosesnya, lalu cek `queue`. Blocker provider/storage yang terpisah tetap berlaku.
- **State/schema gagal:** cari `SCHEMA_UNSUPPORTED: Unknown schema version or changed migration checksum; use a compatible binary.` atau `STORAGE_FAILED: Local storage failed; no further external work can be dispatched.` Pakai binary yang kompatibel, cek ruang disk dan permission state (direktori 0700, file 0600), lalu minta integrator memeriksa database bila masih gagal.
- **Antrean penuh:** `QUEUE_FULL: Generation admission reached its configured queue or undecided-draft bound.` Putuskan review draft yang menumpuk dan biarkan job tertunda selesai sebelum meminta tambahan.
- **Revision berubah:** `VERSION_CONFLICT: The expected state version is no longer current.` Jalankan `show` lagi dan review revision terbaru. `REVIEW_NOT_CURRENT_OR_INCOMPLETE` berarti paket belum lengkap atau sumber tidak lagi berlaku; cek pengiriman dan buat draft baru jika bukti sudah usang.

## 9. Isi repo, singkatnya

- `config/settings.json` dan `src/config.rs`: settings nonsecret, batas operasional, dan pembacaan akses integrasi.
- `src/providers/`: komunikasi Coarena/Inferway, pemeriksaan model/jatah, dan respons model yang dibatasi. Persona satu-satunya pemanggil model.
- `src/research/`: Research Engine — adapter sumber (Reddit, RSS, tren manual, observasi, market, peluang), verifikasi, klasifikasi, brief. Nol panggilan model.
- `src/editorial/persona/`: Persona Engine — prompt, plan 5–8 kandidat + verdict, renderer, validator PE-*.
- `src/editorial/memory.rs`: memori editorial dari post yang sudah dibagikan; peringatan repetisi bersifat saran.
- `src/editorial/short/` dan `src/editorial/article/`: pipeline legacy; Article diparkir, keduanya dipertahankan untuk draft lama.
- `src/sources/`: mengambil data publik Binance, membaca katalog peluang, dan menjaga fakta serta angka sesuai sumber.
- `src/storage/`: database SQLite, antrean, revision, audit, export, backup, dan restore.
- `src/scheduler.rs` dan `src/retry.rs`: jadwal WIB, batas percobaan, serta waktu tunggu sebelum mencoba lagi.
- `src/app/`: perintah CLI dan proses utama yang mengatur pekerjaan serta pemulihan setelah restart.
- `src/telegram/`: paket review, kirim/terima pesan, otorisasi, edit, dan keputusan manusia.
- `src/observability.rs`: log JSON dan pembacaan ringkasan metrics/audit dari state tersimpan.

## 10. Batas isi dan tindakan

- Tidak ada auto-post ke X, sekarang maupun lewat approve/jadwal; `shared` hanya catatan laporan lo sendiri, URL-nya pun hanya dicatat.
- Research satu-satunya sumber fakta; Persona tidak boleh menambah fakta. Brief non-market hanya komentar; frame fakta hanya dari brief market dan dirender dalam bahasa Inggris.
- Kategori kandidat A/B/C/D dengan target distribusi jangka panjang 40/30/20/10, bukan kuota per siklus. Skor konteks di bawah gate ditolak keras.
- Tidak membuat prediksi harga, nasihat finansial, hype, atau jaminan profit/eligibility.
- Harga, perubahan, dan volume hanya dari data Binance yang diambil: selalu terkait pair, waktu pengamatan, dan unit USDT; bukan harga USD atau volume global.
- Angka opportunity mengikuti file terverifikasi; supply total bukan sisa supply. Nilai yang tidak diketahui tetap tidak diketahui, dan angka tidak dikarang model.
