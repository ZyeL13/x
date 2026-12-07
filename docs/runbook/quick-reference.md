# SQ-Alpha 2.0 — operator quick-reference

Keep open di sebelah terminal. Baca sumber dan seluruh copy sebelum ambil keputusan; publikasi ke X tetap lo lakukan sendiri.
Panduan lengkap: [README](../../README.md), [operator runbook](operator-runbook.md), [recovery playbook](recovery-playbook.md).
Placeholder `<...>` wajib diganti; ID contoh `1` di panduan lain bukan ID universal. Draft ID, job ID, part ID, dan revision berbeda.

## Terminal, hasil command, dan exit

Pakai binary operasional yang sama dengan README; definisikan di setiap terminal baru:

```sh
sq() { /home/hatch/workspace/x-build/target-c/debug/sq-alpha --project-dir /home/hatch/workspace/x "$@"; }
```

Global flags: `--project-dir <DIR>` (default `.`), `--settings <FILE>` (default `config/settings.json`), `--env-file <FILE>`, `--request-id <ID>`; `--help` dan `--version` tersedia. Path relatif mengikuti project directory. [CLI]
Exit: **0** berhasil/diterima inbox; **2** input/config invalid; **3** gagal/blocked; **4** revision conflict. [Errors]
`Command <id>: pending. Request ID: <request-id>. ...` baru admission; satu controller `run` perlu memprosesnya. Cek `queue`, `show`, dan audit sesudahnya.
Submit ulang payload yang sama dengan request ID sama mengambil hasil durable; keputusan baru pakai ID baru. `Already applied: this request has a durable result.` berarti request lama sudah diproses. [CLI] [Repo]

## Semua command operasional — 24 leaf commands

Notasi: `[...]` opsional, `{a|b}` pilih satu; jangan ikut mengetik kurungnya. `F` = `short` atau `article`, `L` = `market` atau `opportunity`.
Semua syntax/flag tabel ini berasal dari [CLI]; `draft`, review/edit/regenerate, delivery, retry, import, generation, dan perubahan schedule masuk inbox.

| Command dan exact syntax | Fungsi / flag yang biasa dipakai |
| --- | --- |
| `sq init` | Buat private state/schema dan jadwal awal; pertahankan settings yang ada; perlu exclusive lock. |
| `sq doctor` | Baca settings/storage dan hasil integration checks tersimpan; tidak melakukan probe jaringan baru. |
| `sq run [--once]` | Controller utama; `--once` hanya pekerjaan due, tanpa recurring slots atau menunggu future backoff. |
| `sq draft --format <F> --lane <L> [--opportunity <ID>]` | Minta satu job; `--opportunity` wajib untuk opportunity, ditolak untuk market. |
| `sq opportunities check --file <PATH>` | Validasi seluruh file tanpa mengganti katalog; valid secara struktur belum tentu eligible sekarang. |
| `sq opportunities import --file <PATH>` | Antrekan authoritative replacement; ID yang hilang dicabut; tidak membuat draft otomatis. |
| `sq queue` | Job IDs, stages, due/expiry, pause/clock/services, pending commands, unresolved packages. |
| `sq show <DRAFT_ID>` | Current revision, lifecycle, copy, evidence, dan source map; ambil revision dari sini. |
| `sq edit <DRAFT_ID> [--revision <N>] {--file <PATH>|--text <TEXT>}` | Seluruh replacement text; tepat satu input; revision opsional di-resolve saat submit. |
| `sq regenerate <DRAFT_ID> [--revision <N>]` | Linked job dengan evidence lama yang sama; tetap perlu fresh dan memakai budget biasa. |
| `sq review <DRAFT_ID> --revision <N> {--ready|--reject|--shared|--edit <TEXT>|--regenerate} [--reason <TEXT>] [--shared-at <RFC3339>]` | Tepat satu aksi; `--reason` hanya dengan reject, `--shared-at` hanya dengan shared; quote teks/spasi. |
| `sq delivery <PART_ID> --resend` | Explicit resend part failed/uncertain; bisa duplikat; destination berubah dapat membuat package baru. |
| `sq retry <JOB_ID>` | Replacement untuk `quality_failed`, `input_failed`, `expired`, `canceled`, atau `blocked`; bukan job `complete`. |
| `sq metrics` | Cetak durable counters dan queue gauges dalam Prometheus text ke terminal. |
| `sq audit export --file <PATH>` | Private ordered audit JSONL; pakai output path yang terpisah dari database. |
| `sq export <DRAFT_ID> [--revision <N>] [--file <PATH>] [--editable] [--provenance-file <PATH>]` | Copy ke stdout/file; `.json` memilih JSON, `--editable` memilih edit envelope; provenance JSON terpisah. |
| `sq backup` | Offline: langsung snapshot terverifikasi; controller aktif: antrekan, tunggu `backup_result`. |
| `sq restore --file <PATH>` | Offline restore verified `.sqlite3` + receipt `.json`; simpan incident state, rotate namespace, pause generation. |
| `sq generation pause` | Pause generation baru; review/delivery valid tetap berjalan, operasi yang sudah dispatched tetap selesai. |
| `sq generation resume` | Clear operator/clock pause setelah penyebab beres; restore reconciliation dan service blockers tetap diperiksa. |
| `sq generation reconcile [--confirm-sent <ID>\|--confirm-unsent <ID>\|--requeue <ID>\|--discard <ID>]` | List restore items (tanpa flag) atau resolve satu item, offline di bawah controller lock; keempat flag saling eksklusif; urutan: parts dulu, lalu packages, lalu drafts. |
| `sq schedule list` | Baca jadwal database aktif beserta version/definition; JSON awal bukan jadwal live. |
| `sq schedule set <ID> --format <F> --lane <L> --hour <H> --minute <M> [--opportunity <ID>] [--weekdays <DAYS>] [--offset-minutes <N>]` | Set/create/enable dengan definisi lengkap; syarat opportunity sama seperti draft; default offset 420. |
| `sq schedule disable <ID>` | Disable slot berikutnya; job yang sudah admitted tetap ada; aktifkan lagi dengan `schedule set`. |

`--weekdays` memakai comma-separated `monday,tuesday,wednesday,thursday,friday,saturday,sunday`; dihilangkan berarti semua hari. Gunakan revision eksplisit untuk edit/regenerate/export yang mau lo review.
`export` bisa mengambil revision historis valid tanpa mengecek ready/currentness lagi; baca `show` dan waktunya sebelum copy. Restore reconciliation diselesaikan dengan `generation reconcile` (lihat tabel command). [CLI] [Export] [Repo]

## Telegram: reply, konfirmasi, dan status card

Reply sebagai authorized private user ke pesan bot pada namespace/draft/revision yang sedang dibaca; pakai final controls untuk review biasa.
Urutan package: review card (sumber, waktu, delivery/part IDs) → semua copy parts → checklist controls. Header `Review <namespace> draft <id> revision <n> part <index>/<total>` bukan body copy. [Package] [Delivery]

| Exact reply text | Efek | Konfirmasi yang dicari |
| --- | --- | --- |
| `approve` | Nyatakan seluruh checklist; hanya package lengkap dan current yang bisa ready. | `Review response: ` diikuti JSON `status: applied`, `state: ready`, `checklist_asserted: true`; pengulangan bisa `already_applied`. |
| `reject Sudah tidak relevan` | `reject <alasan>`; simpan alasan, lifecycle rejected, cancel unsent parts. | `Review response: ` + JSON `status: applied`, `state: rejected`, `reason` berisi alasan lo. |
| `edit` lalu newline dan `<seluruh-teks-pengganti>` | Validasi proposal lengkap; lolos membuat revision/package baru dan reset approval. | JSON `status: applied`, revision baru, `state: awaiting_delivery`; gagal: `Edit rejected. Rule report: ` + report. |
| `regenerate` | Antrekan linked job dari immutable evidence; belum memakai POST saat baru antre. | `Review response: ` + JSON `status: applied`, `job_id`, `approval_inherited: false`; bukan janji sudah ada copy baru. |
| `shared` | Catat setelah lo sendiri membagikan copy; ordinary report perlu ready. | JSON `status: applied`, `state: shared_reported`; ini self-report, bukan verifikasi X. |
| `/found <PART_ID>` | Reply pada pesan persis yang ternyata terlihat untuk acknowledge uncertain part. | JSON `status: applied`, `part`, `message_id`; audit `human_found`; bukan approve. |
| `/resend <PART_ID>` | Reply pada exact part untuk explicit resend; jika part tak terlihat, pakai CLI `delivery`. | JSON `status: applied` dengan warning duplikat; audit `human_resend`; confirmed parts tetap sent. |

JSON di tabel menunjukkan field/value, bukan urutan serialisasi. Respons bisa mengedit status card atau mengirim notification; pastikan hasil durable lewat `show`/audit kalau Telegram tertunda. [Review]
Checklist approve: `The voice sounds like me.`; `The factual meaning matches the sources.`; `No hype, prediction, or financial advice slipped through.`; `The draft is still timely.` [Checklist]
Edit: pertahankan kalimat/paragraf fakta byte-for-byte, termasuk angka, pair, unit, waktu, URL, dan gas qualifier. Article pakai hasil `export --editable`: `# ` judul, `## ` bagian, `## Penutup`; references dirakit ulang. [Edit]
Edit gagal tidak mengganti revision aktif; proposal gagal tetap tersimpan dan bisa memakai nomor revision. Regenerate yang butuh bukti baru harus diganti permintaan `draft` baru. [Review]

| Exact status-card text / template | Makna operasional |
| --- | --- |
| `Ready: human checklist asserted. Manually copy the text. Sudah gue bagikan: reply shared after sharing it yourself.` | Human approve sudah diterapkan; salin body sendiri, shared setelah publikasi. |
| `Rejected by human review.` | Draft ditolak manusia; baca alasan pada review response/audit. |
| `Revision <old> superseded by human edit revision <new>. Review the new package.` | Approval lama tidak berlaku untuk revisi pengganti; baca package baru. |
| `Superseded after the requested replacement validated.` | Regenerate menghasilkan replacement valid; cari draft penggantinya. |
| `Expired or revoked: this package is incomplete or no longer current. Do not approve the old copy.` | Bukti/versi sudah tidak current; jangan approve copy lama. |
| `Delivery expired before the complete review package was confirmed. Do not approve incomplete copy.` | Lifetime pengiriman habis sebelum package lengkap. |

Producer status: [Review], [Recovery], [Delivery]. Status response `applied` untuk regenerate/resend berarti keputusan diterima, bukan model/send sudah selesai.

## Limits — defaults dan hard bounds

Settings bisa menurunkan beberapa cap; angka berikut mengikuti defaults repo, hard maxima, dan gate kode. [Defaults] [Config]

| ID / batas | Angka dan apa yang dihitung | Enforcement / file |
| --- | --- | --- |
| L01 Model harian | Maksimal **8 reservasi completion POST/hari UTC**; repair, gagal, in-flight, dan outcome unknown tetap terpakai; metadata GET terpisah. Reserve sebelum dispatch, tidak refund. Hari UTC berganti 07:00 WIB. | [Retry] `reserve_operation`; [Config] |
| L02 Job capacity | Default/maksimum **100** unresolved jobs: `queued`, `preparing`, `fetching`, `evidence_ready`, `generating`, `candidate_saved`, `validating`, `repair_queued`, `retry_wait`, `blocked`. | [Repo] `capacity`; [Config] |
| L03 Undecided drafts | Default/maksimum **20**; `awaiting_delivery`, `delivery_uncertain`, `awaiting_review`, **ready** ikut dihitung. | [Repo] `capacity`; [Config] |
| L04 Model spacing/concurrency | Minimal **6 detik** antarstart; maksimal **1 POST in flight**; live provider limit yang lebih ketat tetap berlaku. | [Retry] `reserve_operation`; `src/providers/coarena.rs` |
| L05 POST per job | Maksimal **3 POST total/job**, termasuk transport retry, unknown outcome, dan repair. Retry replacement mempertahankan riwayat/counter original; daily usage tidak reset. | [Retry] `decide`/`reserve_operation`; [Repo] |
| L06 Kandidat/repair | Maksimal **2 candidate-producing responses**, **1 editorial repair**; respons length/schema gagal juga memakai bound kandidat. | [Retry] `decide`; [Repo] `save_candidate`; `src/app/controller.rs` |
| L07 Model backoff | Dasar **15 lalu 45 detik**, jitter deterministik **0–20%**; ambil minimum waktu server/spacing/breaker yang paling lambat; due melewati expiry menjadi expired. | [Retry] `decide`/`due_decision` |
| L08 Breakers market/provider | **3** transient gagal beruntun → open **5 menit**; **1** half-open probe; gagal → **10**, lalu **30 menit**. Auth/quota adalah persistent blocker terpisah. | [Retry] `CircuitBreaker`/`service_outcome` |
| L09 Market GET | Maksimal **3** attempts/acquisition; delay **60/120 detik + 0–20%**; start minimal **60 detik**, cache valid **60 detik**. | [Retry]; `src/sources/binance.rs` |
| L10 Metadata | Start minimal **10 detik**; **3** attempts/refresh, delay **15/45 detik + jitter**; exhausted tunggu minimal **120 detik**; healthy cache **900 detik**. | [Retry]; `src/app/controller.rs`; [Config] |
| L11 Quota reset fallback | Jika reset provider unknown: **hari UTC berikutnya 00:05 = 07:05 WIB**; known reset/server minimum yang lebih lambat tetap menang. Restart tidak menghapus quota. | [Retry] `next_daily_reset`/`service_outcome` |
| L12 Telegram part/envelope | Maksimal **4096 Unicode scalars**, **3500 UTF-16 units**, **16384 bytes**, termasuk header; body dipecah lossless. | [Package] `bounded`/`build` |
| L13 Telegram send | **1 send in flight**, interval chat **1 detik**, maksimal **5 attempts/part/cycle**; definite pre-dispatch retry **5/20/60/120 detik + jitter**. | [Delivery] `reserve_send`; [Retry] |
| L14 Flood/ambiguity | Known flood rejection: max valid server minimum **+1 detik**, tetap **5 attempts**; ambiguous send/timeout/crash → uncertain, **tanpa automatic resend**. | [Retry]; [Delivery] `finish_send` |
| L15 Telegram read/setup | Poll retry dasar **5/15/60 detik + 0–20%**, berulang selama hidup; setup maksimal **3 attempts**. Default long poll **50 detik**, overall **60 detik**. | [Retry]; `src/telegram/receive.rs`, `client.rs` |
| L16 Default editorial slots | `market-short-1` **09:00**, `market-short-2` **17:00 WIB**, harian; `market-article` **Sabtu 10:00 WIB**; satu draft per slot, bukan per pair. | [Defaults]; [Scheduler] `initialize_schedules` |
| L17 Schedule fields | Hour **0–23**, minute **0–59**, offset hanya **420 menit/WIB**; weekdays Senin–Minggu; ID **1–64** ASCII alphanumeric/hyphen/underscore. | [CLI]; [Scheduler] `validate` |
| L18 Catch-up | Hanya slot terbaru **per schedule**, maksimal **30 menit** terlambat, termasuk tepat cutoff; lebih lama `skipped_missed`. Capacity tertahan `deferred_capacity`; tidak backfill sebelum activation. | [Scheduler] `tick_schedules` |
| L19 Job lifetime | Market short **30 menit**; Article market **6 jam**; opportunity min(**6 jam**, verification expiry, known deadline). Lifetime mulai admission. | [Repo] `admit` |
| L20 Market currentness | Close time saat generation maksimal **15 menit**; delivery short/article **30 menit/6 jam**; ready **2 jam/24 jam**; maksimal **5 menit** future. | `src/sources/binance.rs`; [Delivery] `current`; format validators |
| L21 Opportunity currentness | Verification maksimal **24 jam**, future maksimal **5 menit**; active version harus cocok, known deadline belum lewat, supply bukan **0**; unknown tetap unknown. | `src/sources/opportunities.rs` `current_errors`; [Delivery] |
| L22 Opportunity input | Maksimal **131072 bytes (128 KiB)** dan **100 entries**, strict whole-file validation; import valid berisi array kosong mencabut semua ID. | [CLI]; `src/sources/opportunities.rs`; [Repo] `import_catalog` |
| L23 Human input | Edit maksimal **65536 bytes** UTF-8; reject reason nonempty maksimal **2048 bytes**; edit/review tetap divalidasi. | [CLI] `review_command`/`bounded_input`; [Review] |
| L24 Copy | Short maksimal **280 scalars dan 280 X units**, **1–3 kalimat**; Article **300–700 main-text words**, termasuk factual blocks, tanpa judul/headings/references. | `src/editorial/short/validate.rs`, `src/editorial/article/validate.rs` |
| L25 Storage/clock | DB+WAL soft bound default **1 GiB**, generation pause pada **80%**; directory **0700**, file **0600**. Clock drift **>5 menit** memblokir currentness/admission hingga resume. | `src/app/controller.rs`; [Store]; [Scheduler]; [Recovery] |
| L26 Backup | Daily **00:15 UTC/07:15 WIB**; satu catch-up, maksimal **2 maintenance attempts**, **5 menit/backup**; retain **7 daily + 1 pre-migration**, manual terpisah. Simpan snapshot dan receipt. | `src/app/controller.rs`, `src/storage/backup.rs` |

`sq_alpha_model_reservations_total` kumulatif, bukan usage hari ini. `sq_alpha_pending_jobs` hanya subset stages; pakai daftar L02 untuk memahami capacity, bukan gauge itu sendirian. [CLI] [Retry]

## Error lookup — 20 pesan/reason terverifikasi

Full pesan CLI memakai `CODE: message` dari [Errors]; baris doctor adalah diagnostic persis. Provider/review entries bertanda code/reason adalah literal pada surface tersebut, bukan kalimat stderr universal.

| Exact message / code | Makna singkat | Fix singkat / producer |
| --- | --- | --- |
| `ALREADY_RUNNING: State is already running in another controller.` | Exclusive state lock masih dimiliki proses lain. | Pakai satu controller; Ctrl+C pemilik dan tunggu selesai; biarkan lock file. [Store] |
| `SCHEMA_UNSUPPORTED: Unknown schema version or changed migration checksum; use a compatible binary.` | Schema/checksum/integrity tidak diterima binary. | Pakai binary kompatibel, pertahankan state/backup, minta integrator cek; jangan ubah checksum. [Store] |
| `STORAGE_FAILED: Local storage failed; no further external work can be dispatched.` | Local read/write/permission/I/O gagal. | Hentikan dispatch, bereskan disk/permission/writable state dan periksa integrity. [Store] |
| `QUEUE_FULL: Generation admission reached its configured queue or undecided-draft bound.` | Capacity job atau undecided draft penuh. | Selesaikan review/backlog; tunggu job maju sebelum enqueue lagi. [Store] [Repo] |
| `VERSION_CONFLICT: The expected state version is no longer current.` | Revision/state sudah berubah. | `show` lagi, baca revision terbaru, submit keputusan yang sesuai. [Store] [Review] |
| `Integration credentials: SECRET_MISSING.` | Doctor menemukan akses wajib belum tersedia. | Lengkapi melalui setup privat README, restart controller, cek doctor. [CLI] [Config] |
| `Integration credentials: SECRET_INVALID.` | Nilai akses tidak valid, termasuk override environment kosong. | Betulkan konfigurasi privat/override tanpa mencetak nilainya; restart. [CLI] [Config] |
| `NOT_READY: Telegram requires a bot token, private chat ID, and matching authorized_user_id in settings. Stored drafts and queued commands remain processable.` | Integrasi Telegram belum terbentuk. | Lengkapi akses privat dan matching authorized user; Start bot, restart satu controller. [CLI] |
| `CONFIG_INVALID: The complete opportunity file is invalid; the active catalog was not changed.` | Seluruh file gagal parse/validasi. | Perbaiki JSON lengkap sesuai schema, `opportunities check`, lalu import ulang. [CLI] |
| `DAILY_QUOTA_EXHAUSTED` (provider code) | Provider quota habis; berbeda dari cap lokal. | Baca `daily_quota`/`blocked_until` di queue; tunggu reset, buat fresh work bila expired. [Provider] [Retry] |
| `REQUEST_TIMEOUT` (provider code) | Request provider melewati timeout; outcome bisa unknown. | Biarkan bounded retry/backoff; cek queue/audit, jangan menambah draft sebagai probe. [Provider] [Retry] |
| `RATE_LIMITED` (provider code) | Rate limit biasa, belum tentu daily quota. | Tunggu server minimum dan backoff; jangan restart loop untuk mempercepat. [Provider] [Retry] |
| `AUTHENTICATION_FAILED` (provider code) | Provider menolak auth. | Betulkan akses privat, restart, tunggu fresh metadata sukses sebelum resume. [Provider] [Retry] |
| `PRIVATE_RECIPIENT_REQUIRED` (Telegram code) | Destination tidak cocok sebagai private chat. | Perbaiki private destination/authorized user, Start bot, restart setup. `src/telegram/client.rs` |
| `WEBHOOK_CONFLICT` (Telegram setup code) | Bot masih memakai webhook. | Lepas lewat pengelola integrasi pemiliknya atau gunakan bot khusus; restart setup. `src/telegram/client.rs` |
| `UNCONFIRMED_MESSAGE` (Telegram code) | Success payload tidak membuktikan exact destination/text/message. | Cek chat; `/found` exact part jika terlihat, atau explicit resend jika diputuskan perlu. `src/telegram/client.rs` |
| `REVIEW_NOT_CURRENT_OR_INCOMPLETE` (review reason) | Package belum lengkap, source stale, clock/reconciliation gate, atau lifecycle tidak sesuai. | Cek show/queue dan delivery; fresh draft bila bukti usang; jangan approve sebagian. [Review] [Delivery] |
| `EVIDENCE_NOT_CURRENT` (regenerate reason) | Immutable evidence lama gagal generation freshness. | Minta `draft` baru; opportunity perlu verifikasi/check/import yang benar dahulu. [Review] |
| `CLOCK_BLOCKED` (regenerate reason) | Jam host belum dipercaya. | Betulkan clock host, antrekan `generation resume`, pastikan queue clock false. [Review] [Repo] |
| `VALIDATION_FAILED` (review reason) | Proposal edit atau approval gagal format validator. | Baca rule report/audit; pertahankan fakta persis, perbaiki komentar; revision aktif tetap saat edit gagal. [Review] |

## States sekilas — bedakan job, draft, delivery

Jalur ringkas; evidence acquisition dan checkpoint candidate disingkat. `approved` adalah arti human approval pada `ready`, bukan lifecycle terpisah. [Repo] [Review] [Delivery]

```text
job: queued → generating → validating → complete
                                      └→ draft: awaiting_delivery
draft: awaiting_delivery ── package delivered ─→ awaiting_review ── approve ─→ ready [approved]
       └→ delivery_uncertain ── found/resend + complete ─→ awaiting_review
       awaiting_review/ready ── reject ─→ rejected
       currentness habis ─→ expired; restore gate ─→ blocked
       edit valid ─→ awaiting_delivery (revision baru); regenerate valid ─→ superseded (draft lama bila eligible)
       ready ── shared ─→ shared_reported
```

| State / istilah | Arti dan tindakan operator |
| --- | --- |
| `queued` (job) | Menunggu dispatch/prasyarat; cek due, expiry, pause, quota; jangan enqueue duplikat. |
| `generating` (job) | Completion intent sudah reserved; tunggu hasil; crash/unknown tetap menghabiskan budget. |
| `validating` (job) | Saved candidate sedang diperiksa; tunggu report, jangan salin candidate belum passing. |
| `awaiting_delivery` (draft) | Revision valid, package belum lengkap; cek setup/parts/delivery blocker. |
| `delivery_uncertain` (draft) | Ada part ambigu; cocokkan exact pesan lalu found atau explicit resend. |
| `delivered` (delivery) | Semua parts package confirmed; bukan human approval; lanjut baca/review. |
| `awaiting_review` (draft) | Package lengkap; pilih approve/reject/edit/regenerate sesuai freshness. |
| `ready` (draft) | Human checklist asserted; export/copy sendiri jika masih timely, shared setelah dibagikan. |
| `approved` (istilah) | Tidak ada state ini di alur review; cek `ready` dan audit action `approve`. |
| `rejected` (draft) | Human menolak; history tetap ada; pilih fresh work bila masih diperlukan. |
| `expired` (job/draft/delivery) | Deadline/currentness habis; jangan paksa copy lama current; minta fresh draft. |
| `blocked` (job/draft) | Prasyarat/storage/restore menahan proses; baca reason dan recovery playbook sebelum resume. |
| `superseded` (draft) | Replacement valid menggantikan draft lama yang eligible; review package pengganti. |
| `shared_reported` (draft) | Laporan manusia sudah share; aplikasi tidak membuktikan publikasi atau perubahan di X. |

## Checklist harian dan mingguan

**Pagi — lima command**, jalankan satu per satu; doctor exit 3 tetap lanjut inspeksi berikutnya:

```sh
sq queue
sq doctor
sq metrics
sq schedule list
sq opportunities check --file inputs/opportunities.json
```

Baca pause/clock/services, due/expiry, uncertain parts, jadwal DB, dan validitas input; check file bukan bukti current catalog. Jalankan satu `sq run` pada terminal utama jika memang belum hidup dan state sehat.
**Malam — lima command**, jalankan satu per satu; nama audit baru menjaga snapshot malam sebelumnya:

```sh
sq queue
sq doctor
sq metrics
sq backup
sq audit export --file "state/evening-$(date -u +%Y%m%dT%H%M%SZ)-$$.jsonl"
```

Cocokkan keputusan/shared di audit, tangani uncertain parts, dan tunggu `backup_result` sukses beserta receipt; command backup pending bukan bukti selesai. Controller perlu tetap hidup agar slot berikutnya jalan.
**Mingguan:** baca Article lengkap sesuai slot Sabtu, periksa voice/makna/cakupan sumber; cocokkan ready/rejected/shared dengan audit; tinjau backlog/repair/expiry; amankan pasangan backup `.sqlite3` + `.json` terverifikasi. [Review] [Export] [Delivery]

## Do not — delapan kesalahan berisiko

> - Jangan approve stale revision, namespace lama, atau Article yang belum lengkap; baca package terbaru dan `show`.
> - Jangan edit angka/unit/pair/waktu/gas/URL atau menambah fakta yang belum terikat evidence; pertahankan factual bytes.
> - Jangan hapus state, WAL/SHM, `run.lock`, attempts, atau audit saat proses berjalan; hentikan pemilik dengan rapi untuk maintenance.
> - Jangan export audit/copy/provenance ke live DB, WAL, receipt, atau input yang masih diperlukan; writer export menimpa file tujuan. [Export]
> - Jangan jalankan controller kedua, restore live, atau mengira restore langsung membuka generation; reconciliation wajib diperiksa.
> - Jangan resend karena timeout saja atau regenerate untuk Telegram outage; cocokkan chat, gunakan part ID, simpan kemungkinan duplikat.
> - Jangan reset quota dengan restart/hapus counters, ubah jam, atau mengulang submit memakai request ID baru; reservations persisten.
> - Jangan import subset katalog tanpa meninjau pencabutan ID, atau menyamakan total supply/unknown dengan sisa tersedia; verifikasi sumber lagi.

Basis baca: arsitektur §1/§4/§12 dan handoff Phase 2–6 di NOTES; handoff Phase 7 belum tercatat saat pengecekan. README menyebut “100 job belum mulai”; L02 mengikuti semua unresolved stages aktual, sesuai operator runbook O13. Verifikasi statis terhadap source; tidak menjalankan binary/test.

[CLI]: ../../src/app/commands.rs
[Errors]: ../../src/domain/errors.rs
[Repo]: ../../src/storage/repository.rs
[Store]: ../../src/storage/sqlite.rs
[Export]: ../../src/storage/export.rs
[Review]: ../../src/telegram/review.rs
[Edit]: ../../src/telegram/edit.rs
[Package]: ../../src/telegram/package.rs
[Delivery]: ../../src/telegram/deliver.rs
[Checklist]: ../../src/domain/draft.rs
[Recovery]: ../../src/app/recovery.rs
[Retry]: ../../src/retry.rs
[Scheduler]: ../../src/scheduler.rs
[Config]: ../../src/config.rs
[Defaults]: ../../config/settings.json
[Provider]: ../../src/providers/mod.rs
