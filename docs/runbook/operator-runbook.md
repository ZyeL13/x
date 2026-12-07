# SQ-Alpha 2.0: operator runbook

Panduan harian buat zyel. Mulai dari status, baca sumber dan draft, putuskan review, lalu salin sendiri ke X. Semua command di sini memakai CLI yang sama dengan [README](../../README.md). Kalau ada gangguan, pakai [recovery playbook](recovery-playbook.md).

Dokumen ini berisi 19 prosedur, O01–O19. Contoh ID `1` berarti contoh saja: draft ID, job ID, delivery ID, dan part ID punya ruang ID berbeda. Revision juga harus diambil dari state terbaru. Teks dalam `<...>` adalah placeholder yang perlu diganti, bukan nilai siap pakai.

## O01 — Siapkan terminal operasional

Binary mengikuti path pada README. Build dan pemasangan akses dilakukan di setup awal; operasi harian cukup memakai binary yang sudah tersedia. Definisikan shortcut ini lagi pada setiap terminal baru:

```sh
sq() { /home/hatch/workspace/x-build/target-c/debug/sq-alpha --project-dir /home/hatch/workspace/x "$@"; }
sq --help
```

Path relatif dalam argumen aplikasi mengikuti project directory, sehingga `state/audit.jsonl` berarti `/home/hatch/workspace/x/state/audit.jsonl`. Direktori state default berasal dari `config/settings.json`; bila instalasi sengaja memakai direktori berbeda, sesuaikan juga seluruh command diagnostik filesystem/SQLite di bawah.

Command perubahan biasanya cuma masuk command inbox. Output berbentuk `Command <id>: pending. Request ID: <request-id>. ...` dan exit 0 berarti permintaan tersimpan. Controller masih perlu menerapkannya. Simpan request ID supaya lo bisa mengecek hasil atau mengulang submit yang sama dengan identitas yang sama.

| Exit code | Arti operasional |
| --- | --- |
| `0` | Read berhasil atau perubahan diterima antrean; cek hasil akhir lagi. |
| `2` | Input/config invalid. Perbaiki input sebelum submit lagi. |
| `3` | Operasi gagal atau prasyarat tertahan. Baca alasan di queue/audit. |
| `4` | Revision/state conflict. Ambil revision terbaru dengan `show`. |

Jangan menganggap command baru berhasil diterapkan hanya karena terminal keluar 0. Hasil yang sudah diproses bisa dilihat dengan mengulang command ber-request-ID sama; hasil review juga ada pada `show` dan audit. Request ID baru berarti permintaan baru. Reuse ID hanya untuk payload dan keputusan yang sama.

Rujukan: [CLI dan rendering hasil](../../src/app/commands.rs), [command inbox](../../src/storage/repository.rs), [exit codes](../../src/domain/errors.rs), [arsitektur §4](../ARCHITECTURE.md#4-configuration-defaults-and-operator-contracts).

## O02 — Morning check: lihat state sebelum meminta draft

Di terminal kontrol, jalankan terpisah dalam urutan ini:

```sh
sq queue
sq doctor
sq metrics
sq schedule list
```

1. Baca baris awal `queue`: `Generation paused`, `clock blocked`, `reason`, dan JSON `services`. `reason: none`, pause false, serta clock false adalah kondisi tanpa pause lokal. Tetap periksa blocker service; pause false sendiri belum menjamin model siap.
2. Lihat job yang `retry_wait` atau `blocked`, waktu `due` dan `expires`, lalu `Pending commands` dan `unresolved delivery packages`. Waktu numerik itu UTC epoch milliseconds. Antrean lama belum tentu macet: due bisa masih di depan, atau menunggu quota/receiver.
3. Baca `doctor` untuk settings, storage, kredensial yang tersedia, hasil setup Telegram, dan metadata provider tersimpan. Doctor tidak menghubungi layanan baru dan tidak membuat completion.
4. Cocokkan metrics dengan kondisi antrean. `uncertain` perlu keputusan pengiriman; jangan menumpuk draft tambahan untuk mengatasinya.
5. Cocokkan jadwal aktif dengan O15. Jadwal tersimpan di database, sehingga isi JSON awal saja bukan bukti jadwal yang sedang dipakai.

Kalau awal setup masih `unverified`, hidupkan satu controller sesuai O03, biarkan preflight selesai, lalu ulangi `doctor` dari terminal kedua. Metadata provider memakai cache sehat 900 detik dan request metadata berjarak minimal 10 detik. Jangan mengharapkan satu pemanggilan doctor menyegarkan cache itu.

Kalau ada clock/storage/restore blocker, lanjut ke playbook sebelum membuat draft. Kalau cuma provider tertahan, review/reject lokal serta pekerjaan deterministik dari kandidat tersimpan masih bisa berjalan selama storage dan prasyarat review valid.

Rujukan: `print_queue`, `doctor`, dan `print_metrics` di [commands.rs](../../src/app/commands.rs); `Metadata::ready`, `dispatch_metadata`, dan `turn` di [controller.rs](../../src/app/controller.rs); [retry.rs](../../src/retry.rs).

## O03 — Jalankan satu controller dan hentikan dengan rapi

Terminal pertama:

```sh
sq run
```

Biarkan terminal ini hidup untuk jadwal, job, inbox command, dan review Telegram. Terminal kedua dipakai untuk inspeksi/perubahan. Jika controller sudah hidup melalui pengelola proses lain, gunakan controller itu; pesan `ALREADY_RUNNING` berarti jangan memulai pemilik kedua pada state yang sama.

Untuk berhenti, tekan Ctrl+C pada terminal controller lalu tunggu sampai proses benar-benar selesai. Controller menghentikan dispatch baru, menyimpan hasil operasi aktif, dan join worker. Completion default bisa menunggu hingga 180 detik; backup punya batas operasi lima menit. Long polling default meminta hingga 50 detik dengan overall timeout 60 detik. Tunggu proses selesai sebelum menjalankan restore atau controller lain.

Untuk memproses pekerjaan yang sudah due satu kali saat controller utama **sudah berhenti**:

```sh
sq run --once
sq queue
```

`run --once` tidak membuat recurring slot dan tidak menunggu due time di masa depan. Pesan berikut bukan janji antrean kosong:

```text
No immediately executable work remains. Future backoff and blocked delivery work remain queued.
```

Mode ini bisa melakukan setup/poll/send dan pekerjaan jaringan yang segera bisa dijalankan; gunakan `queue`, `show`, `metrics`, atau `doctor` untuk inspeksi saja.

Rujukan: [controller.rs](../../src/app/controller.rs) `run`/`turn`; [workers.rs](../../src/app/workers.rs); [Telegram runtime](../../src/telegram/runtime.rs); [poll client](../../src/telegram/client.rs); [backup timeout](../../src/storage/backup.rs). Perbedaan polling dari desain awal dicatat pada [handoff Phase 6](../../NOTES.md#phase-6-telegram-integration).

## O04 — Minta draft manual dengan identitas permintaan yang jelas

Pilih format yang diperlukan:

```sh
sq --request-id "<request-id-baru>" draft --format short --lane market
sq --request-id "<request-id-baru-lain>" draft --format article --lane market
sq queue
sq audit export --file state/audit.jsonl
```

Jalankan baris draft yang memang lo butuhkan; masing-masing membuat pekerjaan sendiri. Setelah controller memproses, cari hasil command dan `job_admitted` untuk mendapatkan job ID. Setelah revisi valid, event `validation_passed` menghubungkan job dengan draft ID. Buka draft yang sudah ada:

```sh
sq show 1
```

`show` menampilkan lifecycle, revision, copy, source map, dan evidence. `queue` mencetak **job** ID. Jangan memakai nomor dari queue sebagai draft ID tanpa mencocokkan audit/kartu Telegram.

Kalau terminal terputus setelah submit, ulangi command yang sama dengan request ID yang sama. Ini mengambil command yang sudah tersimpan dan tidak menambah permintaan baru. Jangan mengganti payload sambil mempertahankan request ID: inbox tidak mengganti permintaan lama.

Untuk market, data diambil saat job memerlukannya. Batas default tiga pair bukan tiga draft per slot. Source tidak dipoll terus-menerus; GET Binance berjarak minimal satu menit, dan snapshot identik yang masih valid bisa dipakai ulang selama 60 detik.

Rujukan: [enqueue/admit/commit_revision](../../src/storage/repository.rs), [controller evidence acquisition](../../src/app/controller.rs), [Binance adapter](../../src/sources/binance.rs).

## O05 — Baca paket Telegram sampai lengkap

Satu revision dikirim dengan urutan:

1. Review card: format/lane, sumber, observation/verification time, delivery currentness limit, delivery ID, serta daftar part ID.
2. Copy message: body Short Post atau bagian Article. Setiap pesan punya header `Review <namespace> draft <id> revision <n> part <index>/<total>`.
3. Controls terakhir: checklist manusia, copy SHA-256, jumlah karakter, dan instruksi reply.

Paket short normal punya review card, satu copy message, lalu controls. Article bisa punya beberapa copy message. Jangan approve Article dari bagian awal saja; tunggu semua bagian dan controls terakhir. Jumlah parts mengikuti panjang aktual, bukan kuota tetap untuk semua Article.

Batas tiap envelope: maksimal 3.500 UTF-16 units, 4.096 Unicode scalar values, serta 16.384 bytes. Angka `Characters` pada controls adalah scalar count seluruh copy; itu berbeda dari X budget dan berbeda dari panjang envelope Telegram.

Bandingkan header semua parts: namespace, draft ID, dan revision harus sama. Jika muncul status superseded/expired atau ada bagian hilang, buka state lokal sebelum review:

```sh
sq show 1
sq queue
```

Successful send hanya membuktikan delivery. Draft baru menjadi `awaiting_review` setelah seluruh package terkonfirmasi, lalu menjadi `ready` hanya setelah tindakan approve manusia.

Rujukan: [package.rs](../../src/telegram/package.rs) `header`/`build`/`bounded`; [deliver.rs](../../src/telegram/deliver.rs) `reserve_send`/`finish_send`; [review.rs](../../src/telegram/review.rs) `apply`.

## O06 — Approve revision yang sedang lo baca

Sebelum approve, lo menyatakan empat hal pada checklist asli:

- `The voice sounds like me.`
- `The factual meaning matches the sources.`
- `No hype, prediction, or financial advice slipped through.`
- `The draft is still timely.`

Reply ke controls bot yang sesuai dengan teks persis:

```text
approve
```

Alternatif CLI, setelah mengecek revision terbaru:

```sh
sq show 1
sq review 1 --revision 1 --ready
sq show 1
```

Kalau perubahan masih pending, tunggu controller lalu ulangi `show`. Hasil yang dicari `ready`, dengan hasil review `applied` atau `already_applied` pada audit. Kelayakan approval mengecek kembali copy/validator, revision, complete delivery, clock, dan currentness sumber.

| Sumber | Umur saat generation | Sebelum delivery | Sebelum ready |
| --- | --- | --- | --- |
| Market Short Post | Close time maksimal 15 menit | Maksimal 30 menit | Maksimal 2 jam |
| Market Article | Close time maksimal 15 menit | Maksimal 6 jam | Maksimal 24 jam |
| Opportunity | Active version cocok, verifikasi dalam 24 jam, supply bukan nol, deadline masih di depan jika diketahui | Syarat yang sama diulang | Syarat yang sama diulang |

Market source dan verification tidak boleh lebih dari lima menit di masa depan. Window ready yang lebih panjang tidak memperpanjang deadline generation job atau membolehkan pengiriman package yang sudah expired. Untuk opportunity, deadline/verification bisa membuat waktu berlaku jauh lebih pendek daripada 24 jam.

Jika `REVIEW_NOT_CURRENT_OR_INCOMPLETE`, cek apakah package lengkap dan bukti masih berlaku. Jika `VERSION_CONFLICT`, buka `show` lagi dan review versi baru. Jangan submit approval untuk revision lama dengan harapan akan diterapkan pada revision pengganti.

Rujukan: [checklist](../../src/domain/draft.rs), [review approval](../../src/telegram/review.rs), [delivery currentness](../../src/telegram/deliver.rs), [startup expiry](../../src/app/recovery.rs), [arsitektur §10.3](../ARCHITECTURE.md#103-distinct-work-review-and-delivery-states).

## O07 — Reject dengan alasan yang bisa ditindaklanjuti

Reply pada pesan bot revision terkait:

```text
reject Sudah tidak relevan
```

Alternatif CLI:

```sh
sq review 1 --revision 1 --reject --reason "Sudah tidak relevan"
sq show 1
sq audit export --file state/audit.jsonl
```

Gunakan alasan spesifik: sumber sudah usang, makna memberi kesan sisa supply, atau komentar terasa seperti prediksi. Alasan wajib nonempty untuk Telegram dan maksimal 2.048 bytes pada implementasi. CLI tanpa `--reason` punya alasan default, tetapi alasan yang jelas lebih berguna saat review mingguan.

Reject membatalkan parts lama yang belum perlu dikirim dan menyimpan riwayat. Reject tidak menghapus kandidat, source snapshot, ataupun audit. Untuk membuat alternatif, pilih regenerate pada O09 jika bukti masih fresh, atau draft baru jika memerlukan bukti baru.

Rujukan: [review.rs](../../src/telegram/review.rs) `Action::Reject`/`cancel` dan [CLI review arguments](../../src/app/commands.rs).

## O08 — Edit komentar sambil menjaga fakta persis

Untuk edit singkat di Telegram, reply berisi `edit`, lalu **seluruh** copy pengganti, bukan potongan perbedaan:

```text
edit
<seluruh-teks-pengganti>
```

CLI untuk teks pendek:

```sh
sq review 1 --revision 1 --edit "<seluruh-teks-pengganti>"
```

Untuk Article atau edit panjang, alurnya lebih enak lewat file:

```sh
sq show 1
sq export 1 --revision 1 --editable --file state/edit-1.txt
```

Buka file itu di editor lokal. Pertahankan kalimat/paragraf fakta byte-for-byte: pair/project, nilai, tanda, unit, window waktu, observation time, qualifier gas, deadline, serta URL resmi. Angka di komentar sendiri, termasuk kata bilangan, akan ditolak. Fakta baru perlu input terverifikasi/snapshot baru.

Untuk Article, pertahankan envelope `# ` judul, `## ` bagian, dan `## Penutup`. Dalam setiap bagian, prose paragraphs harus tetap mendahului factual blocks; jangan menyisipkan komentar setelah factual block bagian itu. Blok `## Sumber` opsional dirakit ulang dari ledger. Marker edit-file tidak ikut menjadi format copy final. Jangan menempel header Telegram ke file edit.

Setelah menyimpan file:

```sh
sq edit 1 --revision 1 --file state/edit-1.txt
sq show 1
sq audit export --file state/audit.jsonl
```

Alternatif setara: `sq edit 1 --revision 1 --text "<seluruh-teks-pengganti>"`. Pilih satu jalur submit. Input edit maksimal 65.536 bytes dan UTF-8 valid.

Edit gagal menyimpan proposal beserta validation report, tetapi revision aktif tetap. Baca alasan/rule report di respons Telegram, hasil command, atau event `human_review` dalam audit. `show` menampilkan revision aktif yang valid; itu tidak menampilkan proposal gagal sebagai copy baru. Proposal gagal tetap memakai nomor revision, jadi revision valid berikutnya tidak selalu bertambah tepat satu dari revision aktif.

Edit lolos menghasilkan revision baru dan package review baru. Approval lama direset; baca dan approve package baru. Parts lama yang sudah sent/in-flight tetap punya riwayat dan tidak berubah menjadi approval versi baru.

Rujukan: [human-edit parsing](../../src/telegram/edit.rs), [edit transaction](../../src/telegram/review.rs), [editable export](../../src/storage/export.rs), [arsitektur §9](../ARCHITECTURE.md#9-human-adjustments-and-revision-semantics).

## O09 — Regenerate bila bukti lama masih layak

Reply ke pesan bot revision terkait:

```text
regenerate
```

Alternatif CLI, pilih salah satu:

```sh
sq review 1 --revision 1 --regenerate
```

```sh
sq regenerate 1 --revision 1
```

Lalu periksa:

```sh
sq queue
sq audit export --file state/audit.jsonl
```

Regenerate mengantrekan linked job dengan evidence immutable yang sama. Antre saja belum memakai POST, tetapi saat dijalankan ia memakai budget model biasa. Market evidence untuk regenerate harus masih memenuhi generation freshness 15 menit; window ready 2 jam/24 jam bukan izin memakai evidence lama untuk generate lagi.

Jika `EVIDENCE_NOT_CURRENT`, buat draft baru agar mendapatkan source snapshot baru:

```sh
sq draft --format short --lane market
```

Pilih `--format article` untuk Article. Untuk opportunity, verifikasi input kembali, import versi yang benar, lalu request ID aktif sesuai O17–O18. Jangan hanya mengganti timestamp tanpa memeriksa sumber lagi.

Draft lama yang belum diputuskan baru superseded setelah replacement berbeda yang valid berhasil commit dan revision asal masih sesuai. Draft ready/shared tidak kehilangan riwayat approval. Copy yang sudah pernah delivered bisa deduplicated; regenerate bukan cara memaksa resend.

Rujukan: [Action::Regenerate](../../src/telegram/review.rs), [replacement commit/deduplication](../../src/storage/repository.rs), [freshness](../../src/sources/binance.rs).

## O10 — Salin ke X dan catat setelah benar-benar dibagikan

Setelah `show` menyatakan `ready`, ekspor exact copy dan jejak sumber terpisah:

```sh
sq export 1 --revision 1 --file state/copy-1.txt --provenance-file state/copy-1.sources.json
```

Untuk short, salin body copy ke composer X. Untuk Article, salin seluruh teks sesuai urutan, termasuk factual blocks dan referensi sumber yang menjadi bagian copy. Jika menyalin dari Telegram, lepaskan header `Review ...` pada setiap copy part, pertahankan body dan urutan bagian, serta jangan ikut menyalin review card/checklist.

Periksa lagi teks yang dipaste sebelum lo menekan tombol publikasi di X. Export tidak menandai shared dan tidak mengecek currentness/ready ulang; ia bisa mengekspor revision historis yang valid. Gunakan lifecycle dan sumber dari `show`, lalu putuskan apakah masih timely saat dibagikan.

Sesudah lo sendiri membagikan teks, reply:

```text
shared
```

Alternatif CLI:

```sh
sq review 1 --revision 1 --shared
sq show 1
```

Hasil yang dicari `shared_reported`. Ini laporan manusia; aplikasi tidak menghubungi atau memverifikasi X. Kalau X gagal mempublikasikan, jangan catat shared. Edit langsung di X tidak menjadi revision aplikasi.

Jika lo lupa mencatat hingga draft expired, CLI mendukung laporan historis dengan waktu aksi sebenarnya:

```sh
sq review 1 --revision 1 --shared --shared-at "<waktu-publikasi-RFC3339>"
```

Waktu harus antara pembuatan passing revision dan sekarang. Ini mencatat historical self-report, supplied time, receipt time, serta apakah sebelumnya ready; bukan membuat bukti review tepat waktu. Jangan mengarang waktu agar stale draft terlihat current.

Rujukan: [export.rs](../../src/storage/export.rs), [Action::Shared](../../src/telegram/review.rs), [arsitektur §10.3](../ARCHITECTURE.md#103-distinct-work-review-and-delivery-states).

## O11 — End-of-day check

```sh
sq queue
sq metrics
sq audit export --file state/audit.jsonl
```

1. Cocokkan semua teks yang dibagikan dengan `shared_reported`, dan draft yang ditolak dengan `rejected`.
2. Buka setiap draft yang masih membutuhkan keputusan dengan `sq show <draft-id>`. Ready tetap dihitung dalam undecided cap sampai disposition berubah.
3. Jika ada uncertain part, cek chat dan jalankan recovery pengiriman. Jangan menyimpulkan sent dari adanya `send_started` saja.
4. Periksa audit `backup_result` terbaru sesuai O14. `backup_intent` saja belum hasil backup.
5. Jika lo ingin slot besok berjalan, biarkan controller hidup. Jika harus mematikannya, Ctrl+C dan tunggu selesai; besok hanya slot yang memenuhi catch-up yang bisa dikerjakan.

Audit export bersifat privat dan berisi riwayat/aktor/draft. File itu adalah salinan untuk inspeksi, bukan input restore state.

Rujukan: [repository capacity](../../src/storage/repository.rs), [audit export](../../src/storage/export.rs), [recovery](../../src/app/recovery.rs), [backup result](../../src/app/controller.rs).

## O12 — Weekly Article review: baca argumen dan cakupan sumber

Lakukan pada package Article Sabtu 10:00 WIB atau Article manual. Buka revision lengkap dan, bila perlu, edit envelope:

```sh
sq show 1
sq export 1 --revision 1 --editable --file state/edit-1.txt
```

Short menuntut ringkas dan satu factual frame. Article perlu pemeriksaan sepanjang tulisan:

- Judul 5–12 kata, maksimal 100 karakter, tanpa angka/prediksi/hype buatan.
- Satu lead, 2–4 bagian dengan heading berbeda, 1–3 prose paragraphs per bagian, satu closing. Tiap authored paragraph maksimal 120 kata.
- Main text 300–700 kata termasuk factual blocks, tetapi tanpa judul, heading, dan referensi. Jangan memenuhi target dengan paragraf yang mengulang makna.
- Market memakai minimal tiga factual blocks berbeda yang mencakup minimal dua pair. USDT, Binance, observation time, dan rolling window tidak berubah menjadi klaim seluruh market atau penyebab pergerakan harga.
- Opportunity menjelaskan apa yang gratis, siapa membayar gas, deadline/unknown, total supply/unknown, dan batas verifikasi manusia. Sisa supply, allocation, eligibility, atau langkah klaim tidak boleh disimpulkan dari ketiadaan data.
- Referensi berasal dari evidence sebenarnya. Cek apakah komentar di sekitarnya membuat makna sumber bergeser meskipun kalimat faktanya masih persis.
- Baca sambungan antarpart Telegram. Parts lengkap dan checksum yang dicetak tidak menggantikan semantic review manusia.

Setelah membaca, pilih approve/reject/edit/regenerate pada O06–O09. Jika Article tidak punya cukup sumber, reject atau lengkapi verified notes; jangan menambahkan angka/cerita baru hanya supaya panjang.

Rujukan: [ArticleValidator](../../src/editorial/article/validate.rs), [ArticlePlan schema](../../src/editorial/article/plan.rs), [brief/coverage](../../src/editorial/article/brief.rs), [arsitektur §8.3](../ARCHITECTURE.md#83-articlevalidator).

## O13 — Weekly metrics review: bandingkan progres dan batas

```sh
sq metrics
sq queue
sq audit export --file state/audit.jsonl
```

`metrics` saat ini mencetak durable counters yang sudah ada, lalu lima gauges pada tabel di bawah. Tidak ada target success-rate atau biaya dolar universal yang dijanjikan kode. Pakai perbandingan antarperiode audit, kondisi due/expiry, dan batas eksplisit ini.

| Angka/status | Cara membacanya | Batas atau kondisi normal yang bersumber |
| --- | --- | --- |
| `sq_alpha_pending_jobs` | Subset tahap queued/retry/evidence/candidate/repair yang dicetak CLI | Pada idle setelah pekerjaan selesai bisa 0; bukan penghitung seluruh job yang menghabiskan capacity. |
| `sq_alpha_blocked_jobs` | Job pada stage blocked | Idle sehat tanpa blocker bisa 0; nilai positif perlu alasan di queue/audit. |
| `sq_alpha_undecided_drafts` | Awaiting delivery, uncertain delivery, awaiting review, dan ready | Default cap 20; dekat cap berarti review backlog, bukan izin menambah queue. |
| `sq_alpha_uncertain_parts` | Part yang tidak punya acknowledgment pasti | Setelah semua delivery direkonsiliasi harus 0; setiap nilai positif memerlukan pemeriksaan. |
| `sq_alpha_pending_commands` | Command belum diproses | Bisa sesaat positif; pada idle setelah controller memproses harus 0. |
| `sq_alpha_model_reservations_total` jika sudah ada | Reservasi sepanjang riwayat instalasi | Counter kumulatif, **bukan** penggunaan hari ini. Batas model adalah 8 per UTC day. |
| `sq_alpha_telegram_send_total{outcome="confirmed"}` | Send terkonfirmasi | Delivery bukan approval; baca juga human review audit. |
| `sq_alpha_telegram_send_total{outcome="uncertain"}` | Riwayat ambiguity | Tidak turun setelah reconciliation; gauge uncertain parts yang menunjukkan sisa saat ini. |
| `sq_alpha_provider_unknown_cost_total` | Respons tanpa cost yang dilaporkan | Nilai ini berarti cost tidak diketahui; jangan membaca cost absent sebagai nol. |
| Heartbeat `database_bytes` + `wal_bytes` | Ukuran storage pada audit | Default soft bound 1 GiB, generation pause pada 80%; disk filesystem masih perlu ruang nyata. |

Cap job konfigurasi default 100. Pemeriksaan admission menghitung stage `queued`, `preparing`, `fetching`, `evidence_ready`, `generating`, `candidate_saved`, `validating`, `repair_queued`, `retry_wait`, dan `blocked`. README menyebutnya “100 job belum mulai”; secara implementasi pekerjaan yang sedang jalan/tertahan juga ikut menghabiskan kapasitas. Jangan memakai gauge pending CLI sebagai angka seluruh capacity.

Kalau perlu menghitung penggunaan harian persis dan command `sqlite3` tersedia, jalankan query baca-saja ini. SQLite yang dibundel aplikasi tidak otomatis menyediakan CLI `sqlite3` di shell:

```sh
sqlite3 -readonly /home/hatch/workspace/x/state/sq-alpha.sqlite3 "SELECT utc_day, count(*) AS reserved_model_attempts FROM attempts WHERE operation='model' AND utc_day=strftime('%Y-%m-%d','now') GROUP BY utc_day;"
```

Tidak ada row berarti belum ada reservasi hari UTC ini. Maksimal 8 pada settings default; settings boleh menurunkan cap. Reservasi gagal, repair, in-flight, dan outcome unknown tetap dihitung. Hari UTC berganti pukul 07:00 WIB; fallback reset provider yang tidak diketahui adalah UTC berikutnya 00:05, yaitu 07:05 WIB.

Di audit, bedakan `validation_passed`, complete delivery, `human_review` action approve/reject, expiry, retry, dan deduplication. Satu job bisa valid dan delivered tetapi tidak pernah approved. Tidak ada rasio keberhasilan “normal” tetap di desain. Jika repair/expiry bertambah, baca penyebabnya sebelum menambah frekuensi jadwal.

Rujukan: [actual metrics CLI](../../src/app/commands.rs), [counter writes dan capacity](../../src/storage/repository.rs), [reservation/reset policy](../../src/retry.rs), [maintenance sizing](../../src/app/controller.rs), [arsitektur §14.2](../ARCHITECTURE.md#142-basic-metrics-without-another-service). Read models tambahan di [observability.rs](../../src/observability.rs) tidak berarti otomatis ada command CLI baru.

## O14 — Weekly backup check dan backup manual

```sh
sq backup
sq audit export --file state/audit.jsonl
```

Saat controller berhenti, hasil langsung berbentuk `Backup verified: <path> (schema <version>, SHA-256 <checksum>).` Saat controller aktif, command diantrekan. Tunggu `backup_result`: worker result yang sukses punya `success: true` dan `receipt`; backup langsung menyimpan receipt dengan checksum. `command_processed` yang hanya menyebut backup queued belum membuktikan snapshot selesai.

Daily backup due pukul 00:15 UTC, yaitu 07:15 WIB. Saat terlambat, controller mengejar sekali dan memberi maintenance priority pada content worker yang idle. Operasi aktif selesai dahulu. Batas satu backup lima menit dan maksimal dua percobaan maintenance. Jika keduanya gagal, baca penyebab dan buat backup manual sesudah storage dibereskan.

Retention otomatis menyimpan tujuh daily snapshot terverifikasi dan satu pre-migration snapshot. Manual backup tidak otomatis dibatasi menjadi tujuh. Backup gagal tidak menghapus backup valid sebelumnya.

Pilih path backup dari output/receipt, lalu cocokkan pasangan file di shell:

```sh
ls -l /home/hatch/workspace/x/state/backups/
stat -c '%a %n' /home/hatch/workspace/x/state /home/hatch/workspace/x/state/backups
stat -c '%a %n' "/home/hatch/workspace/x/state/backups/<nama-backup>.sqlite3" "/home/hatch/workspace/x/state/backups/<nama-backup>.json"
sha256sum "/home/hatch/workspace/x/state/backups/<nama-backup>.sqlite3"
```

Directory harus 0700; file snapshot dan receipt dibuat 0600. Buka receipt JSON pasangannya di editor, cocokkan `checksum` dengan SHA-256, `schema_version`, `started_at`, `completed_at`, dan path. `.partial` bukan backup selesai. Jangan menjalankan restore pada live installation hanya untuk mengecek file mingguan.

Simpan pasangan `.sqlite3` dan `.json` di media durable yang lo kontrol. Database backup tidak menyertakan settings, file input asli, atau akses integrasi. Restore perlu binary/schema kompatibel dan prosedur offline/reconciliation pada R16–R18 di playbook. Audit export/copy text tidak dapat menggantikan database backup.

Rujukan: [backup copy/verify/retention](../../src/storage/backup.rs), [backup dispatch/result](../../src/app/controller.rs), [arsitektur §10.6](../ARCHITECTURE.md#106-backup-and-restore).

## O15 — Pahami slot default dan missed slot

```sh
sq schedule list
```

| Schedule ID saat init | Default cadence | Yang dibuat |
| --- | --- | --- |
| `market-short-1` | Setiap hari 09:00 WIB = 02:00 UTC | Satu market Short Post dari snapshot configured pairs. |
| `market-short-2` | Setiap hari 17:00 WIB = 10:00 UTC | Satu market Short Post. |
| `market-article` | Sabtu 10:00 WIB = Sabtu 03:00 UTC | Satu market Article. |
| Maintenance backup | Setiap hari 07:15 WIB = 00:15 UTC | Backup; terpisah dari editorial schedules. |

Pair default BTCUSDT, ETHUSDT, SOLUSDT. Slot hanya meminta draft. Tidak ada approval atau tindakan X yang dijadwalkan.

Saat `run` hidup/restart, tiap schedule menilai slot setelah activation/cursor. Hanya slot terbaru **per schedule** yang boleh catch up, dan harus paling lambat 30 menit setelah waktunya. Misalnya slot 09:00 masih bisa admitted pada 09:20 dan tepat 09:30; setelah 09:30 lewat, slot itu skipped. Init pertama setelah 09:00 tidak backfill waktu sebelum activation.

`skipped_missed` adalah disposition slot, bukan error bahwa draft pernah dikirim. Penyebab tersimpan bisa:

- `missed_cutoff`: slot lama atau sudah lebih dari 30 menit saat dievaluasi.
- `capacity_cutoff`: tadinya `deferred_capacity`, tetapi capacity/budget belum tersedia hingga cutoff lewat.
- `opportunity_ineligible`: explicit opportunity schedule tidak bisa admission untuk input aktif tersebut.

`deferred_capacity` adalah satu slot durable yang menunggu queue/draft/daily-budget capacity. Tick berikutnya tidak membuat salinan slot. Tidak semua skip menulis reason yang sama di event audit; disposition/reason lengkap ada pada `schedule_slots`.

Untuk inspeksi slot lengkap, bila `sqlite3` tersedia:

```sh
sqlite3 -readonly -header -column /home/hatch/workspace/x/state/sq-alpha.sqlite3 "SELECT s.external_id, datetime(t.scheduled_at_utc/1000,'unixepoch') AS scheduled_utc, t.disposition, t.reason, t.job_id FROM schedule_slots t JOIN schedules s ON s.id=t.schedule_id ORDER BY t.scheduled_at_utc DESC, t.id DESC LIMIT 30;"
```

Job yang sudah admitted juga punya lifetime: market short 30 menit; market Article 6 jam; opportunity paling lambat 6 jam, verification expiry, atau known deadline, mana yang lebih cepat. Restart besok tidak menghidupkan market commentary yang sudah expired.

Rujukan: [settings defaults](../../config/settings.json), [scheduler.rs](../../src/scheduler.rs), [job admission](../../src/storage/repository.rs), [arsitektur §11](../ARCHITECTURE.md#11-scheduler-specification).

## O16 — Ubah, disable, atau aktifkan kembali schedule

Lihat definisi saat ini dahulu:

```sh
sq schedule list
```

Contoh mengubah short pagi menjadi hanya Senin–Jumat pukul 09:00 WIB:

```sh
sq schedule set market-short-1 --format short --lane market --hour 9 --minute 0 --weekdays monday,tuesday,wednesday,thursday,friday --offset-minutes 420
sq schedule list
```

Tunggu controller memproses sebelum mengharapkan output list berubah. Untuk mengembalikannya menjadi setiap hari, submit lengkap:

```sh
sq schedule set market-short-1 --format short --lane market --hour 9 --minute 0 --weekdays monday,tuesday,wednesday,thursday,friday,saturday,sunday --offset-minutes 420
```

Contoh mengganti Article mingguan dengan definisi lengkap yang sama seperti default:

```sh
sq schedule set market-article --format article --lane market --hour 10 --minute 0 --weekdays saturday --offset-minutes 420
```

Untuk mematikan satu schedule:

```sh
sq schedule disable market-short-1
```

Untuk mengaktifkannya lagi, pakai `schedule set` dengan seluruh definisi yang diinginkan. Tidak ada subcommand `schedule enable`. `set` juga membuat ID baru kalau belum ada. ID 1–64 karakter ASCII alphanumeric, hyphen, atau underscore; hour 0–23, minute 0–59, weekday tidak kosong, offset hanya 420. Jika flag weekdays dihilangkan, CLI memakai semua hari.

Edit meningkatkan version dan activation/cursor. Ia tidak replay slot lama yang sudah consumed. Disable/set tidak membatalkan job yang sudah admitted; slot yang sudah materialized menyimpan definition sendiri. Jangan memakai edit jadwal untuk memaksa backfill. Kalau memang butuh draft baru sekarang, pakai O04 dan perhitungkan budget.

JSON schedule hanya diimpor saat belum ada row schedules. Mengedit `config/settings.json` lalu restart tidak mengganti schedule database yang sudah ada. Untuk settings non-schedule, perubahan dibaca pada proses baru sesuai README.

Rujukan: [ScheduleCommand](../../src/app/commands.rs), [ScheduleDefinition::validate/set/initialize_schedules](../../src/scheduler.rs), [persisted slot schema](../../src/storage/schema/001.sql).

## O17 — Masukkan mint/free-mint opportunity yang sudah diverifikasi

Sumber katalog default adalah `inputs/opportunities.json`. Lo memeriksa sumber resmi sendiri, lalu menyimpan **seluruh** file melalui editor. Aplikasi membaca file itu tanpa discovery, kunjungan URL, pengecekan kontrak, atau tindakan wallet/mint.

Contoh bentuk file di bawah memakai fixture editorial repo. URL dan waktu adalah contoh, bukan peluang aktif. Sebelum dipakai operasional, ganti dengan data yang benar-benar lo verifikasi dan waktu verifikasi sebenarnya:

```json
{
  "schema_version": 1,
  "opportunities": [
    {
      "id": "sample",
      "project": "Layer2",
      "kind": "free_mint",
      "what_is_free": "biaya mint",
      "deadline": null,
      "supply": null,
      "costs": "gas_only",
      "official_url": "https://example.org/",
      "verification_url": "https://example.org/source",
      "verified_at": "2026-12-07T09:30:00Z",
      "verified_by": "<label-operator-lokal>",
      "verified_notes": ["Klaim memerlukan pemeriksaan kelayakan dari proyek."]
    }
  ]
}
```

Aturan parser yang perlu dicek sebelum save:

| Field/bound | Aturan aktual |
| --- | --- |
| File | UTF-8, strict JSON, `schema_version: 1`, maksimal 128 KiB dan 100 entries; settings bisa lebih kecil. Duplicate/unknown fields dan file setengah jadi ditolak seluruhnya. |
| `id` | Unik, 1–64 karakter lowercase ASCII huruf/angka/hyphen; tanpa hyphen depan/belakang. |
| `project` | Nama terverifikasi nonempty maksimal 80 karakter, tanpa control characters. |
| `display_name_ascii` | Opsional untuk nama yang sudah sesuai; wajib secara praktis jika nama asli di luar copy alphabet. Faithful ASCII maksimal 80 karakter, tanpa `.`, `?`, `!`, markup, link, atau emoji. |
| `kind` | Tepat `airdrop` atau `free_mint`. |
| `what_is_free` | Nonempty plain ASCII maksimal 160 karakter, tanpa leading/trailing whitespace, link, markup, control, atau emoji. |
| `deadline` | Field wajib hadir: RFC3339 dengan zona eksplisit, atau `null` bila unknown. |
| `supply` | Field wajib hadir: string integer desimal nonnegative sampai u64, atau `null`. JSON number bukan string supply yang valid. Ini announced total supply. |
| `costs` | Tepat `fully_free` atau `gas_only`; renderer gas-only menyebut `gas tetap dibayar pengguna`. |
| URL resmi/verifikasi | Canonical absolute HTTPS, ASCII encoded, maksimal 512 bytes; tanpa credential, whitespace, control, atau backslash. Trailing slash URL host-only perlu canonical, misalnya `https://example.org/`. |
| `verified_at` | RFC3339; import menolak waktu lebih dari lima menit di masa depan. Eligibility juga memerlukan verifikasi tidak lebih tua dari 24 jam. |
| `verified_by` | Label manusia lokal nonempty maksimal 160 bytes, tanpa control; tidak dikirim ke model. |
| `verified_notes` | Opsional, maksimal 10 notes; tiap note nonempty plain ASCII maksimal 240 karakter dengan larangan literal copy yang sama. |

Sesudah save lengkap, jalankan:

```sh
sq opportunities check --file inputs/opportunities.json
sq --request-id "<request-id-import-baru>" opportunities import --file inputs/opportunities.json
sq audit export --file state/audit.jsonl
```

`check` mencetak `Valid opportunity catalog: <count> entries, hash <hash>.` kalau struktur valid. Itu belum menyatakan semua entries eligible **sekarang**. Supply nol, verification tua, dan deadline lewat bisa tetap tersimpan sebagai history tetapi tidak boleh dipakai generate/review.

`import` mengganti seluruh katalog setelah controller memproses. ID yang hilang dari file dicabut; file valid dengan array kosong berarti mencabut seluruh katalog. File invalid tidak mengganti katalog. Bytes input disimpan pada command saat submit, sehingga mengedit file setelah submit tidak mengubah import yang sudah antre.

Cari `catalog_import` dan hasil command yang sukses, lalu cek status sesuai O18. Import tidak membuat draft otomatis. Untuk peluang terpilih yang aktif dan eligible:

```sh
sq draft --format short --lane opportunity --opportunity contoh-peluang
```

Atau pilih Article:

```sh
sq draft --format article --lane opportunity --opportunity contoh-peluang
```

Jika fakta wajib terlalu panjang untuk short, perpendek input dengan setia pada sumber atau pilih Article. Jangan menghapus qualifier gas/deadline agar muat.

Rujukan: [parse_file/literal_copy/checked_https](../../src/sources/opportunities.rs), [atomic import](../../src/storage/repository.rs), [CLI check/import](../../src/app/commands.rs), [fixture asal](../../src/editorial/fixtures.rs), [arsitektur §5.3](../ARCHITECTURE.md#53-verified-opportunity-file).

## O18 — Cek status opportunity dan alasan tidak eligible

Tidak ada subcommand `opportunities list` atau `opportunities status` pada CLI ini. Gunakan pemeriksaan file, hasil import di audit, serta bound evidence pada draft:

```sh
sq opportunities check --file inputs/opportunities.json
sq queue
sq audit export --file state/audit.jsonl
sq show 1
```

Baris `show` hanya untuk draft yang memang sudah ada. Jika admission opportunity gagal, belum tentu ada draft yang bisa di-show. Cocokkan request ID dan hasil command di audit; parser CLI membungkus input invalid dengan pesan umum, sedangkan eligibility detail berasal dari `Opportunity::current_errors` dan validation reports.

Untuk melihat entry **aktif di database**, bukan sekadar file yang mungkin belum diimport, integrator/operator dengan `sqlite3` bisa memakai query baca-saja ini. Ganti slug contoh di query:

```sh
sqlite3 -readonly -header -column /home/hatch/workspace/x/state/sq-alpha.sqlite3 "SELECT o.external_id, o.active, o.version_hash, json_extract(e.value,'$.verified_at') AS verified_at, json_extract(e.value,'$.deadline') AS deadline, json_extract(e.value,'$.supply') AS announced_total_supply FROM opportunities o JOIN source_snapshots s ON s.id=o.snapshot_id JOIN json_each(CAST(s.raw AS TEXT),'$.opportunities') e ON json_extract(e.value,'$.id')=o.external_id WHERE o.external_id='contoh-peluang';"
```

No row berarti ID belum ada pada history database tersebut. `active=0` berarti revoked. `active=1` masih perlu pemeriksaan waktu/supply/version berikut:

| Alasan | Pesan tepat dari `current_errors` | Tindakan |
| --- | --- | --- |
| Revoked atau source version draft berbeda | `Opportunity is revoked or its active source version changed.` | Cocokkan authoritative catalog dan bukti draft; buat draft dari versi aktif yang benar. |
| Verifikasi tua/terlalu future | `Verification must be within the past day and at most five minutes in the future.` | Periksa ulang sumber, rekam timestamp sebenarnya, check/import ulang. |
| Deadline lewat, termasuk tepat sekarang | `The stored deadline has passed; select a current opportunity.` | Pilih peluang current; jangan memperpanjang deadline berdasarkan dugaan. |
| Supply tepat nol | `Announced supply is zero; this opportunity is ineligible.` | Jangan enqueue; perbarui hanya jika sumber resmi memberi fakta baru. |

Supply unknown (`null`) bukan nol dan tidak boleh disajikan sebagai unlimited/sisa tersedia. Deadline unknown juga bukan berarti selamanya terbuka. Mengubah entri atau label verifikasi dapat menghasilkan version baru; draft yang terikat versi sebelumnya akan gagal currentness walau ID sama. Periksa verifikasi/deadline lagi sebelum review, bukan hanya saat import.

Rujukan: [current_errors](../../src/sources/opportunities.rs), [catalog versions/admit](../../src/storage/repository.rs), [draft evidence export](../../src/storage/export.rs), [delivery version check](../../src/telegram/deliver.rs).

## O19 — Jaga backlog dan pause generation saat perlu

Untuk berhenti meminta generation baru sambil menyelesaikan review/delivery yang valid:

```sh
sq generation pause
sq queue
```

Pause adalah command durable, jadi tunggu hasil controller. Review/reject dan pengiriman yang memenuhi prasyarat tetap berjalan. Operasi jaringan yang sudah dispatched tidak ditarik kembali. Clock/storage/restore blocker bisa membatasi pekerjaan tambahan meski pause operator hanya untuk generation.

Putuskan draft yang menumpuk melalui O06–O10 dan selesaikan uncertain parts pada playbook. Jangan mengubah counters/database untuk membebaskan cap. Untuk membuka pause setelah penyebab beres:

```sh
sq generation resume
sq queue
sq doctor
```

Resume membersihkan pause/clock flag jika tidak ada restore reconciliation yang unresolved. Ia tidak menghapus service blocker/provider quota; storage maintenance juga bisa memasang pause lagi bila ukuran masih di atas threshold. Jika `restore_reconciliation` muncul, ikuti R18; CLI belum punya perintah penyelesaian reconciliation restore.

Rujukan: [Pause/Resume/capacity](../../src/storage/repository.rs), [maintenance](../../src/app/controller.rs), [retry persistent prerequisites](../../src/retry.rs).

## Seperti apa output dan draft yang sehat

### Contoh metrics pada antrean idle yang sudah dibereskan

Berikut lima gauge yang benar-benar dicetak CLI, dengan kondisi semua pekerjaan selesai dan tidak ada review/delivery tertahan:

```text
sq_alpha_pending_jobs 0
sq_alpha_blocked_jobs 0
sq_alpha_undecided_drafts 0
sq_alpha_uncertain_parts 0
sq_alpha_pending_commands 0
```

Ini contoh state kosong/selesai, bukan target konstan saat bekerja. Cumulative counters boleh lebih dari nol dan tidak reset saat restart. Metrics tidak sendiri membuktikan provider/Telegram siap; pakai doctor dan queue bersama. Normal bounds tetap yang di O13, bukan angka throughput atau success rate buatan.

### Contoh potongan doctor setelah pemeriksaan aktual tersimpan

```text
Settings: valid (schema 1, Coarena gpt-6-luna, fixed WIB).
Integration credentials: configured; values redacted.
Storage: domain schema, migration checksums, and integrity valid.
Telegram token present: true; chat ID present: true; authorized user configured: true. Values redacted.
Telegram private recipient setup: verified; live reachability: verified by a stored successful poll/send; last getUpdates result: success; last send result: confirmed.
Provider: stored fresh model/free eligibility and quota checks passed.
Stored drafts are available through queue, show, and export.
```

Baris last send bisa tetap `unverified` jika belum pernah ada send; poll sukses yang tersimpan sudah cukup untuk pemeriksaan reachability Telegram. Doctor juga mencetak batas free allowance yang bergantung akun. Nilai token/chat/key tidak dicetak. Doctor bukan jaminan jaringan akan berhasil pada operasi berikutnya dan tidak menghapus pause operator/clock.

### Contoh Short Post yang terikat fixture

Contoh body dari price frame pada `editorial/fixtures.rs` dan renderer `sources/facts.rs`, memakai commentary fixture. Harga dan timestamp di sini adalah data contoh repo, bukan pengamatan market saat lo membaca panduan:

```text
BTC/USDT di Binance tercatat 97000.12 USDT pada 2026-12-07 10:00 UTC. Gue nyimak catatan ini pelan-pelan.
```

Fakta ada di depan, quote USDT/venue/waktu tetap, lalu komentar dengan standalone `Gue`. Tidak ada prediksi, perhitungan baru, link buatan, atau hype. Short harus 1–3 kalimat, masing-masing maksimal 32 kata, actual scalar count dan conservative X budget masing-masing maksimal 280. URL opportunity dihitung minimal 23 units atau panjang URL sebenarnya bila lebih besar. Emoji opsional maksimal satu dari 🙂 🤔 👀 📝 🔎 🌱; tiap emoji menghabiskan dua X units.

Untuk opportunity fixture, factual frame berbunyi:

```text
Layer2: biaya mint gratis, gas tetap dibayar pengguna, tenggat belum diketahui.
```

Copy lengkap menambahkan komentar yang lolos validator dan exact official URL pada baris terakhir. Jangan mengganti “gas tetap dibayar pengguna” menjadi “semua gratis”.

### Contoh Article lengkap dari fixture

Berikut copy Article market yang dirakit dari `article_plan`/`market` fixture, outline Article, factual renderer, dan source references. Ini contoh struktur lengkap dengan data fixture yang sama seperti contoh short, bukan rekomendasi untuk membagikan pengamatan bertanggal lama. Header review Telegram dipisahkan dari copy ini ketika dikirim dalam parts.

```text
Catatan santai tentang data dan batasnya

Gue membaca catatan ini sebagai bahan untuk memahami batas informasi yang tersedia. Cara membaca terasa lebih berguna ketika perhatian tetap pada sumber yang jelas dan kalimat yang bisa diperiksa. Nada santai tetap perlu memberi ruang untuk rasa ragu, terutama ketika potongan informasi terlihat menarik saat dibaca cepat. Catatan pribadi ini mengajak pembaca memahami konteks tanpa menganggap pengamatan sebagai petunjuk untuk bertindak atau sebagai gambaran yang lengkap tentang keadaan di luar sumber.

Membaca pengamatan dengan konteks

Bagian pengamatan perlu dibaca bersama keterangan yang menyertainya. Nama objek, ruang lingkup sumber, dan waktu pencatatan membantu menjelaskan apa yang sebenarnya sedang ditampilkan. Kalimat faktual berikut dipertahankan sesuai sumber agar maknanya tidak bergeser saat dikelilingi komentar. Pembaca bisa membedakan catatan yang terukur dari kesan pribadi yang muncul selama membaca. Pemisahan semacam ini menjaga tulisan tetap jujur terhadap batas pengetahuan dan memberi kesempatan untuk meninjau kembali informasi tanpa tekanan untuk langsung menyimpulkan sesuatu.

BTC/USDT di Binance tercatat 97000.12 USDT pada 2026-12-07 10:00 UTC.

ETH/USDT di Binance tercatat 3000.01 USDT pada 2026-12-07 10:00 UTC.

Menjaga batas penafsiran sumber

Ruang untuk komentar bukan alasan untuk menambahkan kepastian yang tidak tersedia. Informasi yang belum diketahui tetap perlu disebut sebagai keterbatasan, sementara rincian yang sudah tercatat sebaiknya tidak diperluas menjadi cerita lain. Pilihan kata berpengaruh pada kesan yang tertinggal setelah membaca, sehingga penjelasan yang tenang membantu menjaga jarak dari dorongan promosi. Hubungan antara pernyataan dan sumbernya perlu tetap terlihat supaya pembaca dapat menilai catatan ini dengan pemahaman yang seimbang tentang cakupannya.

Volume BTC/USDT di Binance 12000000 USDT dalam jendela 24 jam dari 2026-12-06 10:00 UTC sampai 2026-12-07 10:00 UTC.

Buat gue, hasil pembacaan yang berguna adalah kesadaran tentang apa yang bisa diperiksa dan apa yang masih terbuka. Tulisan ini sengaja memberi tempat bagi ketidakpastian tanpa mengubahnya menjadi dugaan atau arahan. Saat konteks berubah, catatan juga perlu dibaca kembali bersama sumbernya. Sikap hati-hati dalam memilih kata menjaga refleksi tetap proporsional, sehingga pembaca memiliki ruang untuk memahami informasi dengan tenang dan mempertahankan pertanyaan yang memang belum terjawab.

Sumber: Binance https://data-api.binance.vision/api/v3/ticker/24hr
BTC/USDT: pengamatan 2026-12-07 10:00 UTC, hanya pasangan di Binance dengan kuotasi USDT.
ETH/USDT: pengamatan 2026-12-07 10:00 UTC, hanya pasangan di Binance dengan kuotasi USDT.
Data bursa ini tidak mewakili seluruh pasar dan tidak menjelaskan penyebab perubahan harga.
```

Untuk Article opportunity, summary, supply, dan verification blocks wajib ada. Petikan supply/verification dari fixture:

```text
Layer2: total pasokan belum diketahui, sisa pasokan tidak disimpulkan.

Pernyataan diverifikasi manusia pada 2026-12-07 09:30 UTC; sumber tidak menjamin keamanan, kelayakan, alokasi, atau hasil klaim.
```

Petikan opportunity itu adalah factual blocks, bukan Article opportunity lengkap. Gunakan O12 untuk membaca keseluruhan lead, 2–4 bagian, closing, serta sumber pada draft sebenarnya. Validator memeriksa panjang, provenance, dan policy; lo tetap memeriksa makna/voice.

Rujukan contoh: [fixtures.rs](../../src/editorial/fixtures.rs), [fact renderer/references](../../src/sources/facts.rs), [ShortPostValidator](../../src/editorial/short/validate.rs), [ArticleValidator](../../src/editorial/article/validate.rs), [Telegram package](../../src/telegram/package.rs).

## Kesalahan operator yang sering bikin kerja berulang

| Kesalahan | Dampak | Kebiasaan pengganti |
| --- | --- | --- |
| Menambah angka sendiri saat edit | Provenance/numeric validation gagal; revision lama tetap aktif | Pertahankan factual clause persis, refresh sumber untuk fakta baru. |
| Approve dari pesan revision lama | Conflict/rejection; approval tidak berpindah ke revision baru | `show`, baca package baru, baru approve. |
| Review via Telegram lalu mengulang via CLI karena respons lambat | Riwayat aksi tambahan atau already-applied; mudah salah mengira dua draft | Cek state/audit dahulu. Untuk submit ulang CLI yang sama, pakai request ID sama. |
| Menganggap admission exit 0 berarti delivered/ready | Draft bisa belum ada atau masih gagal/blocked | Periksa job, passing revision, package complete, lalu human review. |
| Memakai draft ID pada delivery resend atau job retry | Menyentuh entitas berbeda atau ditolak | Part ID untuk `delivery`; job ID untuk `retry`; draft ID untuk `show/review/export`. |
| Menganggap `opportunities check` menjamin eligible | Entry valid secara struktur bisa stale, zero supply, atau deadline lewat | Periksa active/version dan `current_errors` pada O18. |
| Mengimport subset file sambil lupa entries lain | ID yang hilang revoked | Tinjau seluruh authoritative catalog sebelum import. |
| Menganggap total supply sebagai sisa | Copy menyesatkan walau angkanya berasal dari sumber | Gunakan factual frame total/unknown persis. |
| Regenerate untuk memperbaiki Telegram outage | Menghabiskan model budget dan tidak menyelesaikan ambiguity part lama | Pulihkan delivery; show/export mempertahankan copy yang valid. |
| Restart untuk menghapus quota | Daily reservation dan blockers persisten | Tunggu reset yang tercatat dan buat pekerjaan fresh bila job expired. |
| Menyamakan hari WIB dengan hari budget | Salah menghitung cap ketika melewati 07:00 WIB | Baca `utc_day`, perhatikan reset provider terpisah. |
| Mengedit JSON untuk jadwal yang sudah ada | Schedule database tidak berubah | Gunakan `schedule set`, tunggu controller, periksa list. |
| Menghapus `run.lock` karena file masih ada | Bisa membuka peluang dua controller pada inode berbeda | Lock adalah OS lock; tunggu pemilik selesai, biarkan file tetap ada. |
| Menyalin review header/checklist ke X | Teks yang dipublikasikan bukan exact copy | Gunakan copy export atau hanya body ranges Telegram. |
| Memanggil restore agar antrean terlihat bersih | Review namespace berubah dan reconciliation wajib | Tangani penyebab failure melalui playbook; restore untuk pemulihan state terverifikasi. |

## Catatan kesesuaian sumber

Panduan mengikuti command aktual dan README. Handoff Phase 2–5 yang menyebut fitur belum tersedia adalah catatan historis; Phase 6 sudah mengaktifkan review/edit/regenerate/delivery/retry. Desain awal memakai callback buttons dan polling 10/20 detik, sedangkan implementasi Phase 6 memakai plain reply commands, header di semua copy parts, serta polling default 50/60 detik. Ikuti perilaku implementasi yang juga dijelaskan README.

Satu ketelitian istilah README perlu dicatat untuk integrator: “100 job belum mulai” lebih sempit daripada daftar stage capacity aktual pada O13. Angka cap tetap 100; pengecekan operasional harus menghitung semua stage unresolved yang ditulis di sana. Dokumen ini tidak mengubah README atau perilaku aplikasi.
