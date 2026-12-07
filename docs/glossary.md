# SQ-Alpha 2.0 — glossary

Istilah berikut menjelaskan hal yang terlihat saat lo memakai CLI, membaca kartu Telegram, atau memeriksa berkas state. Job, draft, delivery, dan review adalah alur yang terkait, tetapi statusnya tidak saling menggantikan.

## A

### Adapter
Adapter menghubungkan aplikasi ke layanan luar dan menerjemahkan detail protokolnya ke bentuk netral yang dipakai aplikasi. Contohnya Coarena adapter untuk model dan Binance adapter untuk data market; adapter tidak memutuskan apakah hasil editorial boleh diterima. **Muncul di:** `src/providers/coarena.rs` dan `src/sources/binance.rs`.

### Allowance
Allowance adalah batas token keluaran yang diminta dari provider untuk satu completion, bukan jumlah request harian atau janji jumlah kata. Nilai efektif dapat lebih rendah karena batas akun/model dan dicatat pada attempt. **Muncul di:** `config/settings.json`, `sq doctor`, dan metadata provider yang dibaca `sq queue`/audit.

### Attempt
Attempt adalah satu operasi eksternal yang niatnya disimpan sebelum dispatch, misalnya market GET, model POST, metadata request, atau Telegram send. Hasilnya dapat sukses, gagal, atau tetap tidak diketahui setelah crash; attempt model yang sudah direservasi tidak dihapus dari hitungan cap hanya karena hasilnya tidak ada. **Muncul di:** `attempts` di `state/sq-alpha.sqlite3` dan event audit.

### Audit event
Audit event adalah catatan berurutan tentang perubahan penting, seperti validation, send, review, retry, backup, dan restore. Audit menyimpan kaitan antar-ID serta alasan; export JSONL bersifat privat dan bukan input untuk membangun ulang database. **Muncul di:** `sq audit export --file <path>` dan `audit_events` di state database.

### Authorized user
Authorized user adalah akun Telegram pribadi yang diizinkan memberi aksi review, dan ID-nya harus cocok dengan private chat yang dikonfigurasi. Pesan dari akun atau chat lain tidak boleh mengubah draft. **Muncul di:** `config/settings.json` pada `telegram.authorized_user_id` dan pemeriksaan `sq doctor`.

## B

### Backoff
Backoff adalah waktu tunggu terjadwal sebelum operasi yang boleh dicoba ulang dijalankan lagi. Waktu server minimum, jarak request, breaker, dan expiry tetap dihormati; worker tidak tidur menahan antrean selama menunggu. **Muncul di:** waktu `due` pada `sq queue` dan kolom `not_before` di `jobs`/outbox.

### Backup
Backup adalah salinan database SQLite konsisten yang dibuat dengan online backup API, lalu diverifikasi integrity dan checksum-nya. Simpan pasangan file `.sqlite3` dan receipt `.json`; backup database tidak menyertakan `.env`, settings, atau input asli. **Muncul di:** `sq backup`, `state/backups/`, dan event `backup_result`.

### Breaker
Breaker menghentikan sementara dispatch ke layanan setelah kegagalan transient berulang, lalu mengizinkan satu probe saat masa tunggu berakhir. Statusnya berbeda dari blocker authentication atau daily quota, yang perlu prasyaratnya sendiri dipulihkan. **Muncul di:** bagian `services` pada `sq queue` dan status breaker di state service.

## C

### Candidate
Candidate adalah respons mentah yang diterima dari model dan disimpan sebelum parsing serta validation. Candidate gagal tetap menjadi history; hanya hasil yang lolos validator dapat menjadi revision yang dikirim untuk review. **Muncul di:** attempt dan audit pada `state/sq-alpha.sqlite3`, serta tahap `candidate_saved` di `sq queue`.

### Catch-up
Catch-up adalah admission satu slot jadwal terbaru yang terlewat, jika keterlambatannya masih dalam cutoff 30 menit. Scheduler tidak membanjiri antrean dengan semua slot lama dan tidak mengisi waktu sebelum schedule diaktifkan. **Muncul di:** `schedule_slots` dan event slot pada audit.

### Checksum
Checksum adalah hash SHA-256 untuk mendeteksi perubahan pada migration SQL atau file backup. Migration checksum dan checksum backup menguji artefak yang berbeda; checksum bukan password atau bukti bahwa file aman dari pengubahan oleh orang yang menguasai database. **Muncul di:** tabel `schema_migrations` dan receipt `.json` di `state/backups/`.

### Clock blocked
`clock_blocked` adalah flag state yang menahan admission dan keputusan freshness ketika jam sistem tidak dapat dipercaya. Setelah sinkronisasi jam host dibetulkan, operator meminta `sq generation resume`; service blocker lain tetap bisa menahan pekerjaan. **Muncul di:** `sq queue`, `sq generation resume`, dan kolom `service_state.clock_blocked`.

### Clock jump
Clock jump adalah perbedaan wall clock yang terdeteksi terhadap elapsed monotonic lebih dari lima menit. Aplikasi mencatatnya dan memblokir admission/currentness sampai jam diperiksa dan operator melanjutkan proses. **Muncul di:** event `clock_jump` pada audit serta indikator `clock blocked` di `sq queue`.

### Command inbox
Command inbox adalah antrean durable untuk perubahan dari CLI; proses CLI memasukkan permintaan, lalu controller menerapkan efek domainnya. Output `pending` dengan exit code 0 berarti diterima, bukan berarti perubahan akhir sudah sukses. **Muncul di:** hasil command `Command ...: pending`, `Pending commands` pada `sq queue`, dan tabel `command_inbox`.

## D

### Daily cap
Daily cap adalah batas lokal default delapan model completion POST per hari UTC, mencakup repair, kegagalan, dan outcome unknown. Settings dapat menurunkan cap; metadata GET dihitung terpisah dan provider dapat memiliki quota tersendiri. **Muncul di:** `sq queue`, reservation di `attempts`, dan metrik model.

### Deferred capacity
`deferred_capacity` adalah disposition satu slot jadwal yang menunggu queue, undecided-draft, atau budget capacity. Slot yang sama ditinjau ulang sampai cutoff; ia tidak dibuat ulang setiap tick. **Muncul di:** `schedule_slots.disposition` dan audit scheduler.

### Delivery
Delivery adalah paket review yang dikirim berurutan ke private chat; satu package dapat punya review card, beberapa copy parts, dan controls. State tersimpan mencakup `pending`, `sending`, `retry_wait`, `delivered`, `uncertain`, `failed`, `expired`, atau `canceled`; untuk part, `sent` berarti part itu terkonfirmasi. Istilah “queued” di output operator berarti menunggu, sedangkan state database yang biasa dipakai adalah `pending`. **Muncul di:** kartu Telegram, `sq queue`, dan tabel `outbox_deliveries`/`outbox_parts`.

### Draft
Draft adalah hasil editorial yang disimpan dengan format/lane, lifecycle, revision aktif, evidence, dan sumbernya. Draft baru menjadi `ready` setelah paket lengkap dan lo sendiri menyetujui checklist; setelah itu copy tetap lo salin ke X sendiri. **Muncul di:** `sq show <draft-id>` dan kartu review Telegram.

## E

### Evidence snapshot
Evidence snapshot adalah rekaman immutable dari data market atau versi file opportunity yang dipakai suatu attempt. Snapshot menyimpan raw/normalized data, waktu, identitas sumber, hash, dan fact ledger; bukti baru membuat snapshot/attempt baru, bukan mengubah bukti lama. **Muncul di:** `sq show`, provenance export, dan tabel `source_snapshots`.

### Exit codes (0/2/3/4)
`0` berarti pembacaan sukses atau perubahan diterima; `2` berarti input/config invalid; `3` berarti operasi gagal atau terhalang; `4` berarti revision/state conflict. Khusus mutasi, exit `0` saat admission tidak menjamin controller sudah menerapkan permintaan. **Muncul di:** hasil CLI dan `src/domain/errors.rs`.

## F

### Fact ledger
Fact ledger berisi fakta bertipe yang dibangun dari satu evidence snapshot, termasuk nilai, unit, subjek, waktu, sumber, dan cara render yang diizinkan. Renderer memakai fact ledger agar seluruh klausa fakta tetap utuh; model tidak boleh memindahkan angka ke klausa baru. **Muncul di:** source map pada `sq show`/export dan implementasi `src/sources/facts.rs`.

## G

### Gauge
Gauge adalah angka kondisi saat ini yang dihitung dari state, misalnya uncertain parts yang masih terbuka. Gauge bisa turun setelah pekerjaan selesai, berbeda dari counter yang merekam kejadian kumulatif. **Muncul di:** lima baris `sq_alpha_*` pada output `sq metrics`.

## I

### Idempotency
Idempotency berarti pengulangan permintaan yang sama dikenali sebagai permintaan yang sudah ada, sehingga efek domain tidak diterapkan dua kali secara tidak sengaja. Ini melindungi pemrosesan lokal; ia tidak membuat layanan Telegram menjamin exactly-once send. **Muncul di:** hasil `Already applied`/`already_applied`, command inbox, dan review actions.

### Inbox
Inbox menyimpan command CLI atau Telegram update yang masuk agar bisa diproses durable dan dideduplikasi. Telegram batch dan cursor disimpan bersama sebelum receiver menganggap batch itu sudah diterima. **Muncul di:** tabel `command_inbox` dan `telegram_inbox` di database state.

## J

### Job
Job adalah unit pekerjaan antrean untuk membuat atau mengganti draft, lengkap dengan format, lane, stage, attempt count, due time, dan expiry. Job ID berbeda dari draft ID; `retry` memakai job ID, sedangkan `show` dan `review` memakai draft ID. **Muncul di:** `sq queue`, `sq retry <job-id>`, dan event `job_admitted`.

## L

### Lifecycle
Lifecycle adalah status review draft, seperti `awaiting_delivery`, `awaiting_review`, `ready`, `rejected`, `expired`, `superseded`, atau `shared_reported`. Lifecycle draft terpisah dari stage job dan state delivery. **Muncul di:** `sq show <draft-id>` dan kolom `drafts.lifecycle`.

## M

### Metric
Metric adalah pengukuran operasional seperti counter attempt, retry, validation, atau Telegram send. CLI menampilkan metric dalam format teks Prometheus tanpa perlu menjalankan metrics server. **Muncul di:** `sq metrics` dan tabel `metric_totals`.

### Migration
Migration adalah perubahan schema database bernomor yang diterapkan berurutan dalam transaksi. Startup memeriksa versi dan checksum; schema baru atau migration yang berubah tidak boleh dilewati dengan membuat ulang database. **Muncul di:** event `migration`, tabel `schema_migrations`, dan hasil `sq doctor`.

### Model substitution
Model substitution terjadi bila provider mengembalikan model selain model yang dipilih. Aplikasi mencatat hasilnya sebagai `MODEL_SUBSTITUTED`, mempertahankan candidate bila ada, dan tidak membolehkan hasil itu masuk delivery normal. **Muncul di:** blocker pada `sq queue` dan detail provider attempt/audit.

## N

### Namespace (review namespace 8-byte)
Namespace adalah identitas acak 8-byte, ditampilkan sebagai 16 karakter hexadecimal, yang mengikat pesan review ke instalasi/state saat ini. Restore menggantinya agar reply atau tombol dari state lama tidak bisa mengubah draft hasil restore; namespace bukan credential. **Muncul di:** header `Review <namespace> ...` pada setiap pesan copy Telegram dan kolom `service_state.review_namespace`.

## O

### Outbox
Outbox adalah antrean durable untuk paket Telegram yang menunggu pengiriman, beserta payload dan statusnya. Niat pengiriman disimpan sebelum network dispatch, tetapi outbox lokal tidak dapat menjamin remote exactly-once. **Muncul di:** `outbox_deliveries` di database dan status package pada `sq queue`.

### Outbox part
Outbox part adalah satu pesan berurutan di dalam delivery, misalnya review card, bagian copy, controls, atau status update. Payload/hash dan acknowledgment disimpan per part; part berikutnya menunggu part sebelumnya terkonfirmasi. **Muncul di:** `outbox_parts`, part ID pada kartu Telegram, dan `sq delivery <part-id> --resend`.

## P

### Plan (ShortPlan / ArticlePlan)
Plan adalah struktur yang diminta dari model: `ShortPlan` untuk Short Post atau `ArticlePlan` untuk Article. Plan memilih commentary dan referensi ke fact frames; renderer lokal membuat copy final, lalu validator memeriksanya. **Muncul di:** attempt model, candidate tersimpan, dan file `src/editorial/short/plan.rs` atau `src/editorial/article/plan.rs`.

### Provider
Provider adalah layanan model yang menerima completion request, memeriksa capabilities/quota, dan mengembalikan response netral bagi pipeline. Konfigurasi saat ini memakai Coarena dan model `gpt-6-luna`; provider readiness yang tidak diketahui menahan generation. **Muncul di:** `sq doctor`, `sq queue` pada bagian services, dan `src/providers/`.

## Q

### Quota
Quota adalah batas penggunaan yang ditentukan akun/provider, terpisah dari daily cap lokal aplikasi. Metadata quota yang tidak diketahui bukan berarti unlimited, dan quota provider yang habis menunggu reset tanpa auto-buy atau model swap. **Muncul di:** hasil `sq doctor`, blocker `daily_quota`/`blocked_until` pada `sq queue`, dan audit provider.

## R

### Reconciliation
Reconciliation adalah pencocokan hasil eksternal yang belum pasti dengan state lokal, terutama setelah crash atau restore. Untuk restore, `sq generation reconcile` menampilkan item dan mencatat keputusan operator; selesaikan part sebelum package/delivery, lalu draft, dan periksa jumlah item tersisa sebelum resume. **Muncul di:** command `sq generation reconcile`, reason `restore_reconciliation` pada `sq queue`, dan tabel `restore_reconciliation`.

### Repair
Repair adalah satu completion tambahan yang boleh diminta untuk masalah schema, style, atau panjang yang dapat diperbaiki. Repair memakai daily cap dan batas POST; kegagalan sumber, authentication, model availability, atau quota tidak diperbaiki dengan menyuruh model mencoba lagi. **Muncul di:** tahap `repair_queued` di `sq queue`, prompt repair, dan audit.

### Request ID
Request ID adalah identitas unik untuk command yang dikirim ke CLI inbox. Gunakan ID sama hanya untuk mengulang payload/keputusan yang sama setelah output terputus; permintaan baru harus punya ID baru. **Muncul di:** flag global `--request-id` dan output `Command ... Request ID: ...`.

### Reservation
Reservation adalah pencatatan budget dan intent operasi sebelum dispatch eksternal dimulai. Reservasi model dihitung walau request gagal atau hasilnya unknown; tidak ada refund dengan restart. **Muncul di:** metrik `sq_alpha_model_reservations_total`, tabel `attempts`, dan `src/retry.rs`.

### Restore
Restore adalah penggantian state database secara offline dari pasangan backup terverifikasi. Restore mempertahankan database lama sebagai incident files, mengganti namespace review, menaikkan restore epoch, dan menjeda generation sampai reconciliation selesai. **Muncul di:** `sq restore --file <backup.sqlite3>` dan `state/backups/`.

### Restore epoch
Restore epoch adalah nomor generasi yang dinaikkan setiap restore agar inventory rekonsiliasi dapat dikelompokkan ke operasi restore yang tepat. Ia bukan revision draft dan tidak menyelesaikan reconciliation dengan sendirinya. **Muncul di:** `service_state.restore_epoch` dan tabel `restore_reconciliation`.

### Retry
Retry adalah percobaan operasi baru yang dijadwalkan setelah kegagalan yang memenuhi aturan retry. `sq retry <job-id>` membuat replacement job untuk job terminal yang didukung; ia mempertahankan usage/attempt history dan bukan cara mengulang job complete. **Muncul di:** `sq queue` pada `retry_wait`, `sq retry`, dan `src/retry.rs`.

### Review checklist
Review checklist adalah empat pernyataan manusia tentang voice, kecocokan makna dengan sumber, tidak adanya hype/prediksi/advice, dan ketepatan waktu. Validator otomatis tidak dapat menggantikan penilaian ini; hanya approve manusia yang dapat mengubah draft menjadi `ready`. **Muncul di:** controls terakhir kartu Telegram dan `ReviewChecklist` di `src/domain/draft.rs`.

### Revision
Revision adalah versi bernomor dan immutable dari copy draft, beserta report, evidence, serta source map yang terkait. Edit yang lolos membuat revision baru dan harus direview lagi; edit gagal tercatat tetapi tidak mengganti revision aktif. **Muncul di:** header Telegram `revision <n>`, `sq show`, dan tabel revision database.

### Rule ID (SP-*/AR-*)
Rule ID adalah kode stabil untuk jenis validation check atau violation. Awalan `SP-` mengacu ke aturan Short Post dan `AR-` ke Article, misalnya `SP-NUMBERS` atau `AR-PROVENANCE`; report menunjukkan rule yang perlu dibaca. **Muncul di:** hasil edit/validation, `sq audit export`, serta `src/editorial/short/validate.rs` dan `src/editorial/article/validate.rs`.

### run.lock
`run.lock` adalah file tempat aplikasi mengambil exclusive operating-system lock untuk mencegah dua controller/maintenance owner memakai state yang sama. File boleh tetap ada setelah proses selesai; jangan hapus untuk mengatasi `ALREADY_RUNNING`. **Muncul di:** `state/run.lock` dan error CLI `ALREADY_RUNNING`.

## S

### Schedule
Schedule adalah definisi waktu lokal WIB yang menghasilkan slot permintaan draft; ia tidak menyetujui draft atau melakukan aksi X. Schedule disimpan di database, jadi untuk mengubah jadwal gunakan `sq schedule set` atau `disable`, bukan sekadar mengedit JSON setelah inisialisasi. **Muncul di:** `sq schedule list`, `sq schedule set`, dan `sq schedule disable`.

### skipped_missed
`skipped_missed` adalah disposition slot yang tidak lagi boleh mengejar ketertinggalan, misalnya karena cutoff 30 menit lewat. Ini bukan bukti draft pernah dikirim atau bahwa ada copy yang harus direcover. **Muncul di:** `schedule_slots.disposition` dan query/inspeksi jadwal pada O15.

### Slot
Slot adalah satu kejadian jadwal dengan waktu UTC absolut, versi definisi schedule, dan disposition tersimpan. Keunikan slot mencegah restart atau edit schedule membuat pekerjaan duplikat untuk instant yang sama. **Muncul di:** `schedule_slots` dan event `slot_admitted` pada audit.

### Snapshot
Snapshot berarti rekaman tetap pada satu waktu; istilah ini bisa menunjuk evidence market/opportunity atau snapshot database backup, sesuai konteks. Evidence snapshot dipakai untuk provenance konten, sedangkan backup snapshot dipakai untuk restore. **Muncul di:** `sq show`/provenance dan pasangan file di `state/backups/`.

### Stage
Stage adalah tahap pekerjaan job, seperti `queued`, `fetching`, `generating`, `candidate_saved`, `validating`, `repair_queued`, atau `retry_wait`. Stage bukan lifecycle draft dan bukan state delivery; cek entitas yang benar sebelum memilih command. **Muncul di:** `sq queue` dan kolom `jobs.stage`.

### State dir
State dir adalah direktori privat tempat database, lock, backups, dan recovery files aplikasi berada. Default-nya `state/` di project; permission yang diharapkan adalah 0700 untuk directory dan 0600 untuk file privat. **Muncul di:** `config/settings.json` pada storage directory dan path `state/sq-alpha.sqlite3`.

## U

### Update offset
Update offset adalah cursor Telegram `getUpdates` yang menunjukkan update ID berikutnya untuk polling. Aplikasi menyimpan batch dan offset secara durable sebelum mengakui batch; setelah lama idle, offset dapat dihilangkan sementara untuk menerima kemungkinan ID baru yang lebih rendah. **Muncul di:** request polling Telegram dan `service_state.telegram_offset`.

## V

### Validator
Validator memeriksa plan dan rendered copy terhadap aturan format, karakter/panjang, fakta/provenance, freshness, dan duplikasi. Ia dapat membuktikan cek deterministik tetapi tidak menjamin semua implikasi bahasa alami benar, jadi review manusia tetap diperlukan. **Muncul di:** validation report di `sq show`/audit dan `src/editorial/short/validate.rs` atau `src/editorial/article/validate.rs`.

## W

### WAL
WAL (write-ahead log) adalah berkas SQLite yang mencatat perubahan database saat mode WAL aktif. Simpan bersama database saat menangani insiden; jangan menghapus atau menyalinnya sebagai pengganti backup aplikasi ketika controller masih berjalan. **Muncul di:** `state/sq-alpha.sqlite3-wal` dan konfigurasi SQLite pada `src/storage/sqlite.rs`.
