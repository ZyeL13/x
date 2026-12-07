# SQ-Alpha 2.0: recovery playbook

## R01 — Dalam keadaan darurat: lima command pertama

Pakai shortcut `sq` dari README/operator runbook. Jalankan kelima command **satu per satu**, dalam urutan ini, sebelum mencoba restart, retry, resend, atau restore:

```sh
sq generation pause
sq queue
sq doctor
sq metrics
sq audit export --file "state/incident-$(date -u +%Y%m%dT%H%M%SZ)-$$.jsonl"
```

1. **Pause:** simpan permintaan menghentikan generation baru. `pending` berarti baru antre; controller harus memprosesnya. Pause tidak menarik kembali operasi yang sudah dispatched dan tidak menghentikan review/delivery yang masih valid.
2. **Queue:** catat generation/clock flags, pause reason, service breaker/blocker, job stage, due/expiry, dan unresolved deliveries.
3. **Doctor:** baca hasil settings, storage, akses yang tersedia, dan pemeriksaan integrasi yang sudah tersimpan. `doctor` tidak melakukan probe jaringan baru. Exit 3 saat blocked/unverified bisa diharapkan selama insiden.
4. **Metrics:** catat gauges sekarang, terutama uncertain parts dan pending commands. Counter kumulatif tidak membuktikan hasil satu job.
5. **Audit:** simpan snapshot riwayat privat dengan nama insiden baru. Bedakan intent, hasil yang commit, delivery, dan review. Jika disk penuh atau database rusak, export bisa gagal; catat kegagalan itu dan lanjut ke cabang storage.

**Aman:** pertahankan bukti, baca state, dan pilih prosedur di bawah. **Jangan:** menjalankan controller kedua, menghapus lock/WAL, mengulang semua draft, atau menganggap pending sebagai selesai. Jika salah satu command gagal, simpan pesan dan lanjutkan command diagnostik berikutnya secara terpisah; jangan menutup jalur inspeksi dengan shell `&&`.

**Verifikasi awal:** lo punya pesan error dan state terakhir yang bisa dibaca. Jika controller hidup, pastikan pause akhirnya terlihat pada queue. Jika controller mati, pause tetap queued; jangan menyalakannya sebelum mengetahui apakah masalah storage/clock/restore perlu ditangani lebih dahulu.

Rujukan: [CLI/doctor/queue/metrics](../../src/app/commands.rs), [pause dan command transactions](../../src/storage/repository.rs), [consistent private audit export](../../src/storage/export.rs).

## Cara memakai playbook

Dokumen ini memiliki 18 prosedur, R01–R18. [Operator runbook](operator-runbook.md) menjelaskan rutinitas normal. Semua ID `1` di contoh harus dicocokkan dengan insiden: `show/review/export` memakai draft ID, `retry` memakai job ID, dan `delivery --resend` memakai part ID. Placeholder `<...>` harus diganti; jangan menempel literal placeholder sebagai data kejadian.

Untuk terminal baru, definisikan shortcut yang sama dengan README:

```sh
sq() { /home/hatch/workspace/x-build/target-c/debug/sq-alpha --project-dir /home/hatch/workspace/x "$@"; }
```

Command mutasi masuk inbox. Exit 0 tidak membuktikan perubahan sudah diterapkan. Setelah controller memproses, periksa `queue`, `show`, dan audit; submit ulang command CLI yang sama dengan `--request-id` sama mengembalikan durable result. Jangan memakai request ID lama untuk keputusan berbeda.

Query `sqlite3 -readonly` di dokumen ini adalah diagnostik opsional untuk operator/integrator yang memiliki CLI SQLite. Library SQLite bawaan aplikasi tidak memasang command shell itu. Seluruh query di sini hanya membaca kolom yang disebutkan; tidak ada SQL repair atau perubahan state manual.

| Gejala utama | Prosedur |
| --- | --- |
| Mati saat model/source bekerja | R02 |
| Mati saat Telegram send | R03, kemudian R11 |
| Mati saat commit atau worker/storage gagal | R04 |
| `ALREADY_RUNNING` | R05 |
| Provider transient/down | R06 |
| Provider/local daily quota | R07 |
| Kredensial/auth/free eligibility/model blocker | R08 |
| Telegram send terminal/configuration blocker | R09 |
| Telegram polling berhenti | R10 |
| Part uncertain, perlu found/resend | R11 |
| Database integrity rusak | R12 |
| Migration gagal/newer schema | R13 |
| Migration checksum/backup checksum mismatch | R14 |
| Disk penuh/read-only/permission/soft pressure | R15 |
| Backup dan offline restore | R16 |
| Clock jump atau `clock_blocked` | R17 |
| Resume ditolak setelah restore | R18 |

## R02 — Proses mati saat generation atau source acquisition

**Kenali:** proses berhenti setelah request intent, job terakhir `fetching`/`generating`, atau startup berikutnya mencatat `operation_unknown`. Pada `attempts`, intent tanpa hasil berubah dari `in_flight` menjadi `outcome_unknown`, dengan certainty `outcome_unknown`. Ini state/audit, bukan pesan bahwa provider pasti gagal. Job bisa menjadi `retry_wait` dengan `terminal_reason='recovered_unknown'`, atau expired/input_failed bila bounds habis.

Startup `reconcile` juga mengembalikan `generating`/`validating` ke `candidate_saved` bila response sudah tersimpan sebagai `received`. Kandidat itu diparse/divalidasi dari bytes tersimpan. Tidak perlu request model baru untuk mengulang validation yang belum selesai.

**Aman:** jalankan satu controller setelah storage sehat dan pastikan generation tetap paused selama inspeksi. Market GET dapat diulang menurut freshness/backoff; model intent yang unknown tetap membelanjakan reservasi hari itu. **Jangan:** menghapus attempts/counter, menyalin partial response menjadi draft, atau langsung membuat draft pengganti sebelum memeriksa kandidat/job lama.

Urutan recovery setelah R01 dan memastikan pemilik lama sudah tidak berjalan:

```sh
sq queue
sq doctor
sq run
```

Biarkan `run` pada terminal pertama. Di terminal kedua:

```sh
sq queue
sq metrics
sq audit export --file state/recovery-generation.jsonl
```

Cari `startup_reconciliation`, `operation_unknown`, `candidate_saved`, `validation_started`, dan hasil validation. Perhatikan bahwa saved candidates tetap bisa dinilai saat provider belum siap dan generation operator paused, selama clock/storage valid.

Jika job masih eligible dan recovery tidak perlu ditahan lagi:

```sh
sq generation resume
sq queue
```

Jika job terminal setelah penyebab dibereskan, pilih satu permintaan pengganti dengan job ID:

```sh
sq --request-id "retry-job-<job-id>-<label-insiden>" retry 1
sq queue
```

`retry` menerima `quality_failed`, `input_failed`, `expired`, `canceled`, atau `blocked` dan membuat linked replacement. Original attempts dan daily usage tetap. Ia tidak mengulang job `complete`; gunakan recovery delivery bila passing draft sudah ada. Job opportunity harus masih eligible saat admission pengganti.

**Verifikasi:** audit memperlihatkan unknown intent dipertahankan, kandidat lama tidak hilang, dan hasil replacement/recovery punya ID sendiri. Passing result menghasilkan draft/outbox commit; `complete` belum berarti Telegram delivered atau human ready. Jika job expired, itu hasil yang benar untuk pekerjaan usang; minta pekerjaan fresh jika masih dibutuhkan.

Rujukan: [recovery.rs](../../src/app/recovery.rs) `reconcile`/`reevaluate`; [retry.rs](../../src/retry.rs) `decide`/`reserve_operation`; [controller saved-candidate handling](../../src/app/controller.rs); [terminal retry](../../src/storage/repository.rs).

## R03 — Proses mati saat Telegram send

**Kenali:** audit terakhir punya `send_started` tanpa hasil yang terkonfirmasi. Startup mengubah part `sending` menjadi `uncertain`, delivery menjadi `uncertain`, dan current review draft menjadi `delivery_uncertain` bila sesuai lifecycle. Event `send_unknown` dan counter `sq_alpha_send_unknown_total` merekam perubahan itu.

Pesan bisa sudah tiba di Telegram walau acknowledgment belum commit. Part yang sudah `sent` mempertahankan message ID. Part pending berikutnya menunggu predecessor uncertain selesai; aplikasi tidak otomatis mengirim ulang part ambiguous.

**Aman:** restart satu controller setelah storage sehat, periksa pesan persisnya, lalu lakukan satu reconciliation/resend di R11. **Jangan:** mengirim ulang seluruh Article, regenerate copy yang sudah valid, atau menafsirkan timeout/crash sebagai bukti pesan belum terkirim.

Urutan ketika proses lama sudah berhenti:

```sh
sq queue
sq run
```

Di terminal kedua:

```sh
sq show 1
sq metrics
sq audit export --file state/recovery-send.jsonl
```

Ambil part ID dari review card atau query baca-saja pada R11. Jika pesan persis itu terlihat, reply pada **pesan tersebut**:

```text
/found <part-id>
```

Jika setelah pemeriksaan lo memutuskan perlu kirim lagi, gunakan satu command resend pada R11, bukan dua jalur Telegram dan CLI sekaligus. Jika pause reason `restore_reconciliation`, berhenti di R18: normal `/found` tidak menyelesaikan restore reconciliation.

**Verifikasi:** `human_found` atau `human_resend` tercatat; part confirmed lama tetap sent; package melanjutkan parts yang perlu sampai akhirnya delivered. Draft baru boleh approved setelah seluruh package confirmed dan currentness masih berlaku.

Rujukan: [startup sending-to-uncertain](../../src/app/recovery.rs), [ordered delivery](../../src/telegram/deliver.rs), [found/resend transactions](../../src/telegram/review.rs).

## R04 — Proses mati saat write/commit atau worker berhenti

**Kenali:** state/audit/result terhenti di sekitar commit; sesudah restart request mungkin sudah applied meski terminal belum menampilkan hasil. Storage fault keluar sebagai E03 `STORAGE_FAILED`; worker bisa mengeluarkan pesan dari `controller.rs`/`workers.rs`:

```text
NOT_READY: Content worker disconnected; admission stopped.
NOT_READY: Content worker panicked; admission stopped.
NOT_READY: Unexpected worker result; admission stopped.
```

SQLite transaction mengikat state, audit, counters, dan outbox. Crash sebelum commit tidak boleh dianggap hasil; crash setelah commit tidak boleh diikuti submit baru hanya karena acknowledgment lokal hilang. CLI inbox dan Telegram inbox memakai idempotency masing-masing. Kalau hasil network belum tersimpan saat fatal exit, intent tetap unknown dan ditangani R02/R03.

**Aman:** simpan database/WAL/SHM, perbaiki fault storage dahulu, lalu restart dan periksa durable result. **Jangan:** menjalankan SQL untuk membuat job complete, menghapus journal/audit, menghapus WAL/SHM, atau mengekspor partial candidate sebagai passing draft.

Urutan baca setelah storage bisa diakses:

```sh
sq doctor
sq queue
sq audit export --file state/recovery-commit.jsonl
```

Jika storage masih gagal, lanjut R12–R15. Jika hanya proses mati dan storage lolos, pastikan tidak ada controller lama, lalu:

```sh
sq run
```

Di terminal kedua, ulangi **permintaan asli yang sama** memakai request ID aslinya. Contoh bila yang terputus adalah draft market short:

```sh
sq --request-id "<request-id-asli>" draft --format short --lane market
sq queue
sq audit export --file state/recovery-commit.jsonl
```

Jangan memakai contoh command draft itu bila permintaan asli adalah review/import; ulangi payload aslinya. Jika inbox sudah processed, hasil `Already applied: this request has a durable result.` adalah bukti request tidak dibuat ulang. Untuk Telegram, durable inbox dideduplikasi berdasarkan bot/update ID; jangan mengedit pesan review lama untuk mencoba membuat command baru.

**Verifikasi:** hanya satu command/job intent untuk request ID tersebut, revision aktif sesuai hasil commit, dan tidak ada external dispatch lanjutan ketika storage gagal. Worker panic yang berulang setelah restart memerlukan integrator memeriksa penyebab; retained history tetap jadi bahan investigasi.

Rujukan: [Store::write](../../src/storage/sqlite.rs), [enqueue/process_commands](../../src/storage/repository.rs), [Telegram inbox commit](../../src/telegram/receive.rs), [controller/worker faults](../../src/app/controller.rs), [workers.rs](../../src/app/workers.rs).

## R05 — `ALREADY_RUNNING`: cari pemilik lock, jangan hapus file

**Kenali:** E01 persis:

```text
ALREADY_RUNNING: State is already running in another controller.
```

`StateLock::lock` meng-canonicalize state directory dan mengambil exclusive OS file lock pada `run.lock`. Ini bukan PID file yang basi. `run`, initializer/migration, restore, dan offline backup bisa memegangnya. File boleh tetap ada sesudah pemilik selesai; lock dilepas otomatis saat file handle/proses mati.

**Aman:** identifikasi pemilik dan gunakan satu controller per state. **Jangan:** menghapus/rename `run.lock` saat ada pemilik, menjalankan controller melalui alias path lain, atau memakai broad process kill. Membuat inode lock baru bisa memisahkan dua pemilik dan merusak exclusion.

Command diagnostik Linux, bila `fuser` tersedia:

```sh
fuser -v /home/hatch/workspace/x/state/run.lock
ps -C sq-alpha -o pid,ppid,stat,etime,args
sq queue
```

`fuser` memperlihatkan proses yang membuka file, bukan bukti sendirian bahwa setiap proses itu memegang lock. Cocokkan PID, command, project/settings, serta proses foreground/supervisor yang lo kenal. Queue/audit yang berubah membuktikan progres tersimpan; adanya process atau heartbeat lama saja bukan jaminan worker sehat.

Jika controller yang benar masih hidup, gunakan terminal itu. Kalau perlu stop untuk maintenance, tekan Ctrl+C di terminal pemilik, tunggu operasi aktif selesai, lalu ulangi `ps`. Jika memakai pengelola proses, hentikan instance yang sudah diidentifikasi melalui pengelola yang sama agar ia tidak langsung respawn.

Setelah pemilik lama benar-benar selesai, pilih **satu** operasi yang tadi diperlukan, misalnya:

```sh
sq run
```

Atau, jika memang maintenance offline yang diperlukan, jalankan `restore` melalui R16. Tidak ada langkah menghapus stale lock yang wajib atau dianjurkan. “Aman clear” berarti membiarkan OS melepas lock sesudah proses selesai; file `run.lock` tetap boleh ada.

**Verifikasi:** operasi pilihan memperoleh lock tanpa E01 dan hanya satu controller memproses state. Bila E01 tetap ada, cari proses pemegang lain atau restore/backup aktif; jangan mengubah inode lock untuk memaksa masuk.

Rujukan: [StateLock](../../src/storage/sqlite.rs), [backup/restore locking](../../src/storage/backup.rs), [backup active-controller fallback](../../src/app/commands.rs), [arsitektur §10.1](../ARCHITECTURE.md#101-database-and-transaction-rules).

## Membedakan provider down, quota, dan auth

Doctor/metrics memberi ringkasan, tetapi CLI saat ini tidak memberi label penyebab provider lengkap di metrics. Ketiga masalah bisa sama-sama membuat doctor mencetak E11 dan E12. `Integration credentials: configured; values redacted.` hanya membuktikan akses tersedia secara lokal, bukan key diterima server. Baca queue `services` dan audit untuk klasifikasi sebenarnya.

| Kasus | Bukti pembeda | Implikasi |
| --- | --- | --- |
| Transient/down | E13–E16; job `retry_wait`; provider breaker `Open` dengan `until`, umumnya tanpa persistent blocker | Tunggu not-before/breaker dan bounds; R06. |
| Rate limit biasa | E17 `RATE_LIMITED`, tanpa daily-quota classification | Backoff transient/server minimum, bukan selalu tunggu besok; R06. |
| Provider daily quota | E18 atau audit reason `DailyQuota`; `blocker: "daily_quota"` dan `blocked_until` | Tunggu reset provider; deadline job tetap berlaku; R07. |
| Local daily cap | Reservasi model hari UTC sudah 8 pada settings default; belum tentu ada provider blocker/error | Jangan menyimpulkan provider down; hitung usage hari itu; R07. |
| Auth/ineligible/model contract | E19–E24; blocker seperti `Authentication`, `UnavailableModel`, `UnsupportedCapability`, `ModelSubstituted` | Harus memperbaiki prasyarat; cooldown transient saja tidak menghapusnya; R08. |

`sq_alpha_blocked_jobs` positif menandai stage blocked, tetapi zero tidak menyingkirkan service-wide blocker: job bisa tetap queued/evidence_ready. Doctor bisa masih menampilkan metadata fresh dari sukses sebelumnya setelah completion gagal; queue/audit hasil terbaru tetap perlu dibaca. Nilai `sq_alpha_model_reservations_total` adalah kumulatif, bukan usage hari ini.

Rujukan: [doctor/metrics output](../../src/app/commands.rs), [ProviderCode](../../src/providers/mod.rs), [Coarena classify_response](../../src/providers/coarena.rs), [persistent Services](../../src/retry.rs).

## R06 — Provider down atau transient rate limit

**Kenali:** `TRANSPORT_FAILED`, `REQUEST_TIMEOUT`, `SERVICE_TRANSIENT`, `BODY_INCOMPLETE`, atau `RATE_LIMITED` pada provider/audit (E13–E17). `retry_decision` mencatat `RetryAt(...)`; queue memuat due time. Tiga transient failure berturut-turut membuka breaker service lima menit. Satu half-open probe diperbolehkan setelah due; probe gagal membuka sepuluh menit, lalu paling lama tiga puluh menit per failed probe berikutnya.

**Aman:** biarkan controller menjalankan persisted backoff dan tetap review draft tersimpan. **Jangan:** restart loop untuk mempercepat retry, membuat completion percobaan untuk doctor, mengganti model, atau mengurangi Retry-After server. Provider prerequisite yang belum siap menahan dispatch generation; controller juga tidak melanjutkan market generation hanya karena Binance sendiri tersedia.

Urutan setelah triage:

```sh
sq queue
sq doctor
sq audit export --file state/recovery-provider.jsonl
```

Jika R01 telah memasang pause, provider metadata reads tetap boleh diproses saat generation paused. Biarkan satu `run` hidup. Setelah metadata fresh/eligible dan sebab transient pulih:

```sh
sq generation resume
sq queue
sq doctor
```

Untuk job yang sudah terminal, buat replacement hanya setelah memeriksa penyebab dan currentness:

```sh
sq --request-id "retry-job-<job-id>-<label-insiden>" retry 1
sq queue
```

Model retry dibatasi tiga POST per job, termasuk repair, dengan delay dasar 15 lalu 45 detik plus jitter deterministik 0–20%. Maksimal dua candidate-producing responses dan satu repair. Metadata GET punya spacing minimal 10 detik, refresh retry 15/45 detik, maksimal tiga per refresh, lalu minimal 120 detik sebelum refresh baru. Breaker/server minimum dapat membuat delay lebih panjang. Tidak ada retry yang boleh melewati expiry.

**Yang tetap bekerja:** queue/show/export/metrics/audit, command admission, import/schedule lokal yang memenuhi prasyarat, saved-candidate evaluation, dan review/delivery draft valid. Clock/storage/Telegram punya blocker terpisah.

**Verifikasi:** metadata/result terbaru sukses, queue provider breaker kembali `Closed`, persistent blocker tidak aktif, dan eligible jobs maju tanpa reservasi ganda. Job yang lifetime-nya habis tetap expired; itu tidak perlu dipaksa sukses.

Rujukan: [retry classification/breaker](../../src/retry.rs), [metadata orchestration/job failure](../../src/app/controller.rs), [provider adapter](../../src/providers/coarena.rs).

## R07 — Provider quota atau cap lokal habis

**Kenali:** E18 `DAILY_QUOTA_EXHAUSTED`, reason `DailyQuota`, atau queue service `daily_quota` dengan `blocked_until`. Perhatikan kasus berbeda: cap lokal delapan reservasi model hari UTC bisa menahan dispatch tanpa error daily quota dari server.

**Aman:** baca reset yang tercatat, tunggu, dan review copy yang sudah tersimpan. **Jangan:** menghapus attempts, memundurkan jam, memakai instalasi baru untuk menghindari cap, membeli credit otomatis, atau membuat draft berulang sebagai probe. Restart tidak mengembalikan reservasi.

Urutan:

```sh
sq queue
sq metrics
sq audit export --file state/recovery-quota.jsonl
```

Bila perlu dan CLI SQLite tersedia, periksa pemakaian harian lokal tanpa membaca credential:

```sh
sqlite3 -readonly /home/hatch/workspace/x/state/sq-alpha.sqlite3 "SELECT utc_day, count(*) AS model_reservations FROM attempts WHERE operation='model' AND utc_day=strftime('%Y-%m-%d','now') GROUP BY utc_day;"
```

Semua reservasi model dihitung, termasuk failed, repair, in-flight, dan unknown. Default cap 8 bisa diturunkan lewat settings. Metadata bukan completion POST dan dihitung terpisah. Angka kumulatif metrics bisa lebih dari 8 karena mencakup hari sebelumnya.

Jika reset provider diketahui, pakai waktunya dan server minimum yang lebih besar. Jika unknown, fallback ke hari UTC berikutnya pukul 00:05, yaitu 07:05 WIB. Local day berganti pada 00:00 UTC/07:00 WIB; provider reset belum tentu sama. Controller menyimpan quota blocker terpisah dari transient breaker dan tidak half-open probe POST terus-menerus.

Biarkan `run` memproses reset pada waktunya. Jika pause operator masih aktif setelah reset dan prasyarat lain sehat:

```sh
sq generation resume
sq queue
sq doctor
```

Jika job expired karena reset melewati lifetime, biarkan terminal. Untuk market yang masih lo perlukan, minta fresh work sesudah budget tersedia:

```sh
sq draft --format short --lane market
```

Pilih format sesuai kebutuhan. Untuk opportunity, periksa verification/deadline/active version dahulu. Jangan otomatis replay semua slot yang skipped selama quota habis.

**Verifikasi:** daily query sesuai hari UTC, metadata/quota fresh setelah reset, `daily_quota` cleared saat controller mengevaluasinya, dan pekerjaan baru hanya maju bila quota provider serta cap lokal sama-sama tersedia. Doctor saja bukan angka remaining budget akun yang dijamin.

Rujukan: [next_daily_reset/decide/service_outcome/reserve_operation](../../src/retry.rs), [metadata quota handling](../../src/app/controller.rs), [QuotaStatus::generation_ready](../../src/providers/mod.rs), [Coarena quota response](../../src/providers/coarena.rs).

## R08 — Key hilang, auth gagal, atau free/model contract gagal

**Kenali:** E07/E08 pada doctor untuk akses hilang/invalid, E09 saat provider tidak dibangun, atau E19 `AUTHENTICATION_FAILED` dari 401/403 server. HTTP 402 menjadi E20 `FREE_TIER_INELIGIBLE`; E21–E24 menunjukkan model/capability/substitution/quota-metadata contract yang belum layak. Auth dan quota adalah persistent blockers, bukan transient breaker yang pasti hilang setelah lima menit.

**Aman:** perbaiki akses lewat mekanisme setup privat yang sudah dipakai operator, lalu restart satu controller. Cek bahwa akun free eligible dan credit balance tidak funded; jangan menyimpulkan free dari harga katalog nol. **Jangan:** menulis key/token ke command line, log, audit catatan insiden, atau copy draft; mengganti model sebagai fallback; atau menganggap missing quota metadata berarti unlimited.

Urutan diagnostik:

```sh
sq doctor
sq queue
sq audit export --file state/recovery-auth.jsonl
```

Jika credential/config memang perlu diubah, hentikan controller dengan Ctrl+C dan tunggu selesai. Operator memperbaiki konfigurasi privat menurut README tanpa mencetak nilainya. Environment terminal mengalahkan explicit environment file, termasuk nilai kosong; bereskan override yang salah tanpa dump environment. Setelah selesai:

```sh
sq run
```

Di terminal kedua setelah preflight live selesai:

```sh
sq doctor
sq queue
sq generation resume
sq queue
```

Restart tidak sendiri menghapus persistent provider blocker. Metadata diagnostics dapat berjalan melewati blocker non-quota; metadata sukses yang memenuhi prerequisites membersihkannya dan meng-unblock eligible jobs yang resume stage-nya sesuai. Jika diagnostic `not_before` masih di depan, tunggu waktu itu. Jika model/eligibility tetap ditolak, tetap paused dan periksa integrasi dengan integrator.

**Yang tetap bekerja:** local reads/exports, inbox command, saved candidates, serta review/edit/delivery yang valid dengan evidence tersimpan. Generate/regenerate/retry baru memerlukan provider yang siap sebelum POST. Approval masih memerlukan complete Telegram package dan currentness.

**Verifikasi:** doctor menampilkan configured access dan provider fresh checks passed; queue tidak lagi menampilkan blocker provider aktif, dan result metadata terbaru mendukungnya. Jika job sudah expired saat akses dibetulkan, buat pekerjaan fresh; jangan menghidupkan revision usang.

Rujukan: [credential loading/precedence](../../src/config.rs), [Coarena classify_response/quota preflight](../../src/providers/coarena.rs), [provider codes/readiness](../../src/providers/mod.rs), [persistent blockers](../../src/retry.rs), [metadata success/unblock](../../src/app/controller.rs).

## R09 — Telegram send gagal karena konfigurasi atau rejection terminal

**Kenali:** E10 bila token/private chat/authorized reviewer belum siap. E30 `REJECTED` pada send result perlu dibaca bersama HTTP status dan parsed error classification di attempt tersimpan: 400/401/403 adalah definite terminal/config rejection. E31 `PRIVATE_RECIPIENT_REQUIRED` berarti getChat bukan recipient private yang cocok; E32 `WEBHOOK_CONFLICT` berarti webhook aktif. `UNCONFIRMED_MESSAGE`, malformed success, timeout, dan service outage masuk R11, bukan definite rejection.

Doctor mencetak last send result dan status setup/reachability tersimpan. `send_blocked` khusus 401/403/auth dicatat terpisah dari poll blocker. Parsed 400 bisa membuat part failed tanpa memberi izin generate ulang. Telegram outage tidak menghapus valid copy lokal.

**Aman:** baca draft secara lokal, betulkan bot/private destination/permission, jalankan setup ulang melalui restart, lalu resend part failed secara eksplisit bila masih current. **Jangan:** menghapus webhook bot pihak lain secara otomatis, memindahkan tujuan delivery lama diam-diam, regenerate untuk error transport, atau approve package yang belum lengkap lewat CLI.

Urutan:

```sh
sq doctor
sq show 1
sq audit export --file state/recovery-telegram-config.jsonl
```

Bila doctor hanya menampilkan `REJECTED`, integrator dapat membedakan rejection dengan query baca-saja berikut:

```sh
sqlite3 -readonly -header -column /home/hatch/workspace/x/state/sq-alpha.sqlite3 "SELECT id,part_id,http_status,json_extract(response_json,'$.code') AS code,json_extract(response_json,'$.failure.kind') AS failure_kind,retry_classification FROM attempts WHERE operation='send' ORDER BY id DESC LIMIT 20;"
```

`http_status` adalah status HTTP sebenarnya; parsed Telegram `error_code` dipetakan ke `failure.kind`, misalnya `Http(403)` secara konsep atau object JSON `{"Http":403}` pada query. Flood-control 429 dipetakan ke `FloodControl`, sehingga `REJECTED` saja tidak membedakan forbidden dari rate limit.

Hentikan controller dengan rapi sebelum mengubah konfigurasi. Perbaiki recipient pribadi dan otorisasi yang cocok melalui setup privat operator; tekan Start pada bot. Untuk webhook conflict, lepaskan webhook melalui pengelola integrasi pemiliknya atau gunakan bot khusus. Aplikasi tidak menyediakan command `deleteWebhook` otomatis.

Setelah perbaikan dan controller lama selesai:

```sh
sq run
```

Di terminal kedua:

```sh
sq doctor
sq show 1
sq --request-id "resend-part-<part-id>-<label-insiden>" delivery 1 --resend
sq metrics
sq audit export --file state/recovery-telegram-config.jsonl
```

Kirim command resend hanya untuk part failed/uncertain yang memang memerlukan keputusan itu; lihat R11. Restart reset coordination blockers untuk setup ulang, tetapi tidak otomatis mengulang part failed/uncertain. Part pending yang belum pernah dispatched dapat lanjut setelah setup sukses.

Jika bot/destination fingerprint berubah, delivery lama menjadi `blocked_destination`. Command resend pada part terkait adalah permintaan eksplisit membuat package baru ke verified destination yang baru. Ini dapat mengirim seluruh package baru dan memerlukan review baru; riwayat destination/confirmed parts lama tetap ada. Jangan menganggapnya satu-part resend ke chat lama.

**Verifikasi:** private setup verified, poll/send sukses tersimpan, part yang dipilih confirmed, package complete, lalu `awaiting_review`. Kalau source sudah kedaluwarsa saat Telegram pulih, jangan resend stale copy; buat draft fresh.

Rujukan: [client setup/parsed rejections](../../src/telegram/client.rs), [finish_send](../../src/telegram/deliver.rs), [runtime startup](../../src/telegram/runtime.rs), [destination-aware resend](../../src/telegram/review.rs), [Telegram setup state](../../src/telegram/receive.rs).

## R10 — Telegram polling gagal atau review tidak masuk

**Kenali:** doctor `last getUpdates result` berisi E25–E28 atau E33/E34; audit `telegram_read_failed`/`telegram_read_retry`. Poll transport, timeout, malformed/incomplete batch, dan 5xx mempertahankan cursor lama. Auth/403/409/webhook conflict bisa memblokir receiver. Pesan review yang dikirim ke chat/user salah bisa diabaikan atau ditolak, bukan masalah jaringan.

**Aman:** biarkan read retries berjalan dan review melalui CLI jika draft/package masih memenuhi syarat. **Jangan:** mengubah Telegram offset manual, memakai negative offset untuk membuang backlog, menghapus inbox, atau menganggap tidak ada update berarti approve/reject.

Urutan:

```sh
sq doctor
sq queue
sq metrics
sq audit export --file state/recovery-poll.jsonl
```

Read retry memakai delay dasar 5, 15, lalu 60 detik dengan jitter 0–20%; base tetap paling lama 60 detik, sehingga interval aktual bisa sampai 72 detik sebelum server minimum yang lebih panjang. Poll retry tidak dibatasi total selama proses hidup. Setup punya maksimal tiga percobaan per startup operation; jika exhausted/blocked, perbaiki sebab dan lakukan graceful restart satu controller seperti R09.

Jika perlu memberi keputusan lokal saat receive down, ambil revision yang benar dahulu:

```sh
sq show 1
sq review 1 --revision 1 --reject --reason "Sudah tidak relevan"
```

Contoh itu memilih reject. Approve lewat CLI tetap membutuhkan complete delivery serta currentness; CLI bukan bypass Telegram package gate. Cek audit/result sesudah controller memproses.

Pada outage panjang, aplikasi menandai `telegram_idle_cursor` setelah minimal 24 jam tanpa nonempty batch. Poll berikutnya menghilangkan offset sampai nonempty batch commit, lalu mengadopsi cursor yang baru. Ini mengakomodasi random lower update ID dan exposure Telegram retention; ia tidak dapat memulihkan aksi yang sudah hilang dari Telegram. Jika aksi mungkin hilang, cek state dan ulangi keputusan manusia yang masih berlaku melalui CLI atau reply terbaru.

**Verifikasi:** last poll kembali `success`, `telegram_batch_stored` commit sebelum cursor maju, pending inbox diproses, dan review tepat satu kali sesuai update/request identity. Aksi tidak dikenal/stale perlu diperbaiki pada target revision/reply, bukan dengan reset polling.

Rujukan: [client.poll](../../src/telegram/client.rs), [durable batches/cursor/read retries](../../src/telegram/receive.rs), [authorized review parsing](../../src/telegram/review.rs), [retry receive policy](../../src/retry.rs).

## R11 — Resolve uncertain delivery atau minta resend satu kali

**Kenali:** `delivery_uncertain`, `sq_alpha_uncertain_parts` positif, atau last send `uncertain`. Producer bisa mengembalikan `TIMEOUT`, `TRANSPORT`, `SERVICE_UNAVAILABLE`, `MALFORMED_RESPONSE`, atau `UNCONFIRMED_MESSAGE` (E25–E29). Crash setelah dispatch juga cukup untuk uncertainty. HTTP 200 tanpa full matching `ok=true` result belum confirmation.

**Aman:** cocokkan exact visible bot message, gunakan `/found` bila ada, atau buat satu keputusan explicit resend dengan stable request ID. **Jangan:** meminta remote exactly-once sebagai jaminan aplikasi, resend confirmed parts untuk memperbaiki part lain, atau mengirim kedua jalur resend karena respons belum muncul. Bot API tidak punya idempotency key sendMessage maupun general getMessage/history untuk membuktikan absence.

Urutan identifikasi:

```sh
sq show 1
sq queue
sq metrics
sq audit export --file state/recovery-uncertain.jsonl
```

Ambil part ID dari review card. Jika card tidak tersedia, integrator bisa membaca pemetaan tanpa mengubah state:

```sh
sqlite3 -readonly -header -column /home/hatch/workspace/x/state/sq-alpha.sqlite3 "SELECT p.id AS part_id, d.id AS delivery_id, d.draft_id, d.revision, p.sequence, p.purpose, p.state, p.attempts, p.telegram_message_id, d.reconciliation_required FROM outbox_parts p JOIN outbox_deliveries d ON d.id=p.delivery_id WHERE d.draft_id=1 ORDER BY d.id,p.sequence;"
```

Jika `reconciliation_required=1` berasal dari restore, gunakan R18. Untuk uncertainty biasa, pilih **satu** cabang berikut.

### Pesan persisnya terlihat: positive acknowledgment

Di chat authorized private user, reply ke pesan bot **yang persis mewakili part itu**:

```text
/found <part-id>
```

Kode mengecek private actor/chat, replied-to bot identity, exact saved payload/hash, draft/revision, serta current review namespace. Merespons card sambil menuliskan ID copy part lain akan `PART_REPLY_MISMATCH`. Tidak ada CLI `delivery --found` atau opsi memasukkan message ID sembarang.

`human_found` menyimpan acknowledgment source `human_found` dan message ID. Bila part sudah sent, hasilnya already-applied; bila bukan uncertain, E48 `PART_NOT_UNCERTAIN`. Ini acknowledgment pengiriman, bukan approval.

### Perlu kirim lagi: satu request resend yang bisa diulang idempotently

Setelah memeriksa chat dan menerima kemungkinan pesan duplikat, gunakan part ID serta request ID yang tetap untuk keputusan ini:

```sh
sq --request-id "resend-part-<part-id>-<label-insiden>" delivery 1 --resend
```

CLI mencetak peringatan tepat:

```text
Explicit resend requested: a duplicate Telegram message may appear. Confirmed parts are preserved.
```

Jika terminal terputus atau hasil masih pending, ulangi command itu dengan **request ID dan part ID yang sama**. Ini menghasilkan satu durable resend request, bukan dua keputusan requeue. Jangan membuat request ID baru hanya karena acknowledgment lambat. State already sent memberi `PART_CONFIRMED`; state pending/sending bukan alasan meminta resend lagi.

Untuk ordinary same-destination uncertain/failed part, resend menaikkan resend generation, mengosongkan attempt count siklus pengiriman baru, dan menyimpan riwayat attempts lama. Subsequent pending parts baru bergerak setelah predecessor confirmed. Deduplikasi command lokal tidak dapat mencegah remote duplicate bila attempt lama sebenarnya sudah sampai. “Satu kali” di prosedur ini adalah satu keputusan resend, bukan jaminan satu remote message sepanjang insiden.

Telegram juga menerima `/resend <part-id>` hanya sebagai reply pada exact bot message part tersebut. Gunakan CLI di atas jika part tidak terlihat; jangan mengirim slash command tanpa reply yang cocok. Destination change memiliki perilaku package baru pada R09.

Verifikasi kedua cabang:

```sh
sq show 1
sq metrics
sq audit export --file state/recovery-uncertain.jsonl
```

Cari `human_found` atau satu `human_resend`, lalu `send_result` dengan `success: true` dan part state `sent` untuk parts yang dikirim. Gauge uncertain turun untuk part yang diselesaikan; counters uncertain historis tetap. Paket seluruhnya delivered membuat current draft `awaiting_review`. Jika part baru kembali uncertain, periksa chat lagi sebelum membuat keputusan baru. Jika expired/currentness gagal, jangan memaksa resend.

Known flood rejection berbeda dari ambiguity: retry same unsent part mengikuti max valid server Retry-After/parameters plus satu detik, maksimal lima attempts dalam lifetime. Definite pre-dispatch transport bisa retry 5/20/60/120 detik plus 0–20% jitter, maksimal lima attempts. Generic socket timeout pada send tidak dianggap definite pre-dispatch.

Status card edit juga berbeda: lost acknowledgment bisa retry terhadap message ID yang sama, `message is not modified` dianggap sukses, dan uneditable status card dapat mendapat satu replacement notification terlacak. Jangan regenerate copy untuk membereskan status edit.

Rujukan: [send confirmation/errors](../../src/telegram/client.rs), [ordered sends/finish_send](../../src/telegram/deliver.rs), [found/resend/authorization](../../src/telegram/review.rs), [retry decisions](../../src/retry.rs), [arsitektur §13.3](../ARCHITECTURE.md#133-uncertain-delivery-and-reconciliation).

## R12 — Database corrupt atau integrity check gagal

**Kenali:** startup/doctor menolak storage. Quick-check/foreign-key violation yang dideteksi aplikasi dikembalikan sebagai `StoreError::Schema` dan dapat tampil sebagai E02 `SCHEMA_UNSUPPORTED`. SQLite read/I/O error bisa tampil sebagai E03 `STORAGE_FAILED`. Tidak ada pesan CLI khusus “corrupt DB” yang membedakannya dengan pasti; pesan umum saja belum membuktikan penyebab.

**Aman:** hentikan controller, pertahankan main database bersama WAL/SHM, dan periksa copy/backup terverifikasi. **Jangan:** menjalankan `init` sebagai reset, menghapus database/WAL/SHM, memakai `.recover` pada live state, atau menyalin hanya main SQLite file dari proses yang masih hidup. Saran umum doctor untuk “run init or inspect local permissions” bukan instruksi mengganti state insiden.

Urutan awal:

```sh
sq doctor
sq queue
```

Jika controller masih hidup, Ctrl+C dan tunggu selesai. Setelah semua pemilik state berhenti, pertahankan satu salinan direktori insiden; destination harus nama baru, bukan snapshot lama:

```sh
ls -ld /home/hatch/workspace/x-build
cp -a /home/hatch/workspace/x/state "/home/hatch/workspace/x-build/state-incident-<label-unik>"
```

Jangan menjalankan `cp` itu saat controller masih menulis. `cp -a` di sini adalah preservasi byte-for-byte insiden offline, bukan verified application backup dan bukan bahan yang otomatis dianggap sehat.

Jika SQLite CLI tersedia, lakukan query diagnostik baca-saja:

```sh
sqlite3 -readonly /home/hatch/workspace/x/state/sq-alpha.sqlite3 'PRAGMA quick_check; PRAGMA foreign_key_check; PRAGMA user_version;'
```

Healthy quick_check menghasilkan `ok`; foreign_key_check tidak menghasilkan row; binary saat ini mengenal schema 3. Error membuka/query atau hasil lain perlu integrator. Jangan mengubah user_version/checksum untuk menghindari penolakan.

Jika backup known-good tersedia, lanjut R16. Restore tetap perlu membaca migration/domain rows state insiden untuk mencatat outcomes. Corruption berat bisa membuat restore CLI gagal sebelum replacement. Bila itu terjadi, pertahankan state beserta backup/receipt dan serahkan perbaikan offline ke integrator; CLI belum memiliki force-restore yang melewati inventory outcomes itu. Jangan menciptakan langkah overwrite manual yang menghilangkan gap post-backup.

**Verifikasi:** setelah jalur repair/restore yang didukung selesai, doctor storage line harus valid dan startup integrity lolos. Baca storage line secara eksplisit, jangan hanya exit code doctor. Restore yang sukses tetap paused/reconciliation pending; R18 berlaku sebelum generation bisa dianggap pulih.

Rujukan: [integrity/open/error normalization](../../src/storage/sqlite.rs), [migration verification](../../src/storage/migrations.rs), [restore incident reads](../../src/storage/backup.rs), [doctor](../../src/app/commands.rs).

## R13 — Migration gagal atau binary tidak kompatibel

**Kenali:** E02 pada startup jika schema lebih baru, migration hilang/berubah, atau stored version/checksum tidak sesuai. SQL/I/O failure selama migration bisa menjadi E03. Schema version aplikasi saat ini 3; migration 1, 2, dan 3 diterapkan dalam urutan transaksi terpisah, masing-masing checksum dan user_version commit bersama. Jangan menyimpulkan semua upgrade rollback sekaligus jika migration sebelumnya sudah commit.

**Aman:** hentikan pemilik state, periksa binary yang dipakai dan stage schema, bereskan storage, lalu jalankan binary yang kompatibel dengan migration history itu. Sebelum upgrade, Store membuat pre-migration backup terverifikasi untuk state yang sudah memiliki tables. **Jangan:** menurunkan user_version, mengubah checksum di database, mengedit SQL migration lama agar “cocok”, atau menghapus state agar init terlihat sukses.

Urutan setelah controller berhenti:

```sh
sq --version
sq doctor
ls -l /home/hatch/workspace/x/state/backups/
```

Jika SQLite CLI tersedia:

```sh
sqlite3 -readonly -header -column /home/hatch/workspace/x/state/sq-alpha.sqlite3 'PRAGMA user_version; SELECT version,checksum,applied_at FROM schema_migrations ORDER BY version;'
```

Jika `schema_migrations` belum ada pada state awal, query SELECT akan gagal; catat hasilnya. Jangan membuat rows manual. Integrator mencocokkan release binary dan migration SQL checksums yang seharusnya. Setelah storage/prasyarat binary beres, pilih satu `run` untuk meneruskan open/migration/recovery:

```sh
sq run
```

Lalu dari terminal kedua:

```sh
sq doctor
sq queue
sq audit export --file state/recovery-migration.jsonl
```

Jika perlu rollback melalui snapshot, gunakan R16 dengan binary yang menerima schema backup dan state yang ada. `restore` saat ini menuntut backup schema sama dengan `migrations::VERSION`; ini bukan arbitrary downgrade/upgrade tool. Binary schema 3 tidak langsung menerima backup schema 1/2 melalui restore. Perlu langkah kompatibilitas yang dikelola integrator, bukan perubahan receipt/version.

**Verifikasi:** checksum setiap migration sesuai sumber, integrity valid, audit migration lengkap sampai versi yang binary kenal, lalu startup reconciliation berjalan. Bila incompatibility tetap ada, jangan loop restart/migrate; state tetap dipertahankan untuk integrator.

Rujukan: [migrations::verify/apply](../../src/storage/migrations.rs), [Store::open pre-migration backup](../../src/storage/sqlite.rs), [restore schema requirement](../../src/storage/backup.rs).

## R14 — Checksum mismatch: bedakan migration dan backup receipt

**Kenali:** kedua kasus dapat memakai E02 yang sama. Migration checksum adalah SHA-256 SQL bytes yang disimpan pada `schema_migrations`. Backup checksum adalah SHA-256 **file snapshot** dibanding field `checksum` pada receipt JSON pasangannya. Snapshot hash dan schema version receipt juga diverifikasi sebelum restore. File JSON hilang/invalid bisa menghasilkan E03 alih-alih pesan checksum khusus.

**Aman:** pilih artefak yang benar dan pasangan receipt aslinya; pertahankan mismatch sebagai bukti. **Jangan:** mengedit receipt agar cocok dengan hash baru, memasangkan JSON backup lain, mengubah migration rows, atau mengabaikan checksum karena SQLite masih bisa dibuka.

Untuk dugaan backup mismatch, controller harus berhenti sebelum langkah restore. Periksa file yang dipilih:

```sh
stat -c '%a %n' "/home/hatch/workspace/x/state/backups/<nama-backup>.sqlite3" "/home/hatch/workspace/x/state/backups/<nama-backup>.json"
sha256sum "/home/hatch/workspace/x/state/backups/<nama-backup>.sqlite3"
```

Buka receipt JSON yang sama basename melalui editor; bandingkan checksum/schema/start/completion. Hash berbeda berarti file itu tidak memenuhi receipt; jangan restore file tersebut. Ambil pasangan asli yang terverifikasi atau snapshot valid lain dan lanjut R16. SHA sama sendiri belum menggantikan migration/integrity verification yang restore lakukan.

Untuk migration mismatch, urutan baca:

```sh
sq --version
sq doctor
```

Lalu gunakan query migration R13 dan minta integrator memastikan release yang benar. Tidak ada command `repair-checksum` dalam CLI. Jangan menuliskan nilai SHA arbitrer ke database agar startup lewat.

**Verifikasi:** pasangan backup checksum cocok dan restore validation lolos, atau binary dengan migration bytes yang benar berhasil membuka storage. Jika mismatch belum terjelaskan, state belum pulih dan generation tetap ditahan.

Rujukan: [backup::checksum/verify](../../src/storage/backup.rs), [migration bytes/checksum](../../src/storage/migrations.rs), [E02 mapping](../../src/storage/sqlite.rs).

## R15 — Disk full, read-only state, permission, atau storage pressure

**Kenali:** actual disk/I/O/full fault menghasilkan E03 dan menghentikan external dispatch. Permission mismatch internal berbunyi `Private state requires directory 0700 and files 0600.` tetapi CLI menormalkannya ke storage failure. Soft pressure berbeda: queue `Generation paused: true` dengan reason `storage_pressure`, sedangkan storage masih bisa ditulis.

Default soft bound database+WAL adalah 1.073.741.824 bytes (1 GiB), pause pada 80%. Ini bukan janji filesystem masih memiliki ruang. Heartbeat/audit menyimpan `database_bytes`, `wal_bytes`, dan `storage_pressure`; review/delivery tetap boleh berjalan hanya bila writes dan prasyarat lain sukses. Tidak ada auto-purge canonical history untuk membebaskan ruang.

**Aman:** stop controller sebelum penanganan filesystem, pertahankan state, sediakan ruang/durable volume/ownership yang benar melalui admin instalasi. **Jangan:** menghapus WAL/SHM, menghapus audit/candidates/revisions, menjalankan vacuum/SQL mutation pada state insiden, atau menganggap backup di disk penuh pasti bisa diselesaikan.

Urutan diagnostik:

```sh
sq queue
sq doctor
df -h /home/hatch/workspace/x/state
df -i /home/hatch/workspace/x/state
du -sh /home/hatch/workspace/x/state
stat -c '%a %U %n' /home/hatch/workspace/x/state /home/hatch/workspace/x/state/sq-alpha.sqlite3 /home/hatch/workspace/x/state/run.lock
```

Jika backup directory sudah ada, periksa juga mode directory 0700 dan snapshot/receipt 0600 sesuai R14. `du` mengukur seluruh state termasuk backups, sedangkan admission pressure membandingkan main DB+WAL. Manual backups dapat menumpuk di luar retention daily; jangan menghapus satu-satunya pasangan backup valid demi membuat angka disk terlihat turun.

Untuk permission, integrator memastikan owner dan mode sesuai. Untuk disk/read-only, admin menyediakan ruang dan filesystem yang writable. Untuk soft-size bound yang tetap terlampaui meski disk luas, perlu rencana backup/export/archive ke instalasi yang tepat; tidak ada purge-history command. Perubahan permission/volume ditangani sesuai ownership host, bukan blind recursive chmod.

Sesudah penyebab storage benar-benar beres dan controller lama berhenti:

```sh
sq doctor
sq run
```

Di terminal kedua, simpan hasil yang sebelumnya gagal dan buat backup bila ruang memadai:

```sh
sq audit export --file state/recovery-storage.jsonl
sq backup
sq generation resume
sq queue
```

**Verifikasi:** storage line valid, writes/backup result sukses, dan generation pause tidak dipasang kembali oleh heartbeat berikutnya. Resume command dapat diterima lalu maintenance memasang `storage_pressure` lagi; itu bukti penyebab belum selesai. Model/send yang hasilnya hilang saat write gagal tetap unknown/uncertain dan ditangani R02/R11.

Rujukan: [writer settings/Store::write/error mapping](../../src/storage/sqlite.rs), [maintenance pressure](../../src/app/controller.rs), [backup retention](../../src/storage/backup.rs), [arsitektur §10.5/§14.3](../ARCHITECTURE.md#105-crash-and-ambiguity-recovery).

## R16 — Buat backup terverifikasi dan lakukan restore offline

**Kenali:** perlu titik recovery yang konsisten atau pemulihan dari backup known-good. Backup API memakai bounded 128-page steps, timeout lima menit, integrity/checksum verification, fsync, dan rename atomik. Manual live backup diantrekan ke content worker; daily backup due 00:15 UTC dengan satu catch-up dan satu retry. Jangan menganggap file `.partial` atau `backup_intent` sebagai snapshot sukses.

**Aman:** simpan database snapshot bersama receipt JSON. **Jangan:** backup dengan menyalin hanya main live DB, restore saat controller hidup, menimpa incident files, atau menganggap restore membuktikan review setelah backup pernah terjadi.

Untuk backup saat storage sehat:

```sh
sq backup
sq audit export --file state/recovery-backup.jsonl
```

Offline success langsung mencetak `Backup verified: ...`. Saat controller aktif, tunggu `backup_result`: successful worker envelope mempunyai `success: true` dan `receipt`; offline result mempunyai receipt dengan checksum langsung pada data event. Retention terbaru tujuh successful daily snapshots dan satu pre-migration snapshot; manual tidak otomatis dipangkas ke tujuh. Snapshot tidak mencakup environment file, settings, atau original input files.

Untuk restore, urutannya wajib:

1. Jalankan R01 dan hentikan controller dengan Ctrl+C. Tunggu proses benar-benar selesai; jangan hanya melihat terminal command lain selesai.
2. Pastikan tidak ada pemilik state melalui R05. Jika storage rusak, preservasi direktori offline sesuai R12 dahulu.
3. Pilih snapshot lengkap `.sqlite3` dan `.json` dengan basename sama. Gunakan binary kompatibel; versi restore saat ini memerlukan schema 3. Verifikasi checksum/permissions sebelum memilih file.

```sh
ls -l /home/hatch/workspace/x/state/backups/
stat -c '%a %n' "/home/hatch/workspace/x/state/backups/<nama-backup>.sqlite3" "/home/hatch/workspace/x/state/backups/<nama-backup>.json"
sha256sum "/home/hatch/workspace/x/state/backups/<nama-backup>.sqlite3"
```

4. Cocokkan hash dengan receipt dan pastikan snapshot itu titik recovery yang dimaksud. Opsional pemeriksaan SQLite baca-saja:

```sh
sqlite3 -readonly "/home/hatch/workspace/x/state/backups/<nama-backup>.sqlite3" 'PRAGMA quick_check; PRAGMA foreign_key_check; PRAGMA user_version;'
```

5. Jalankan restore aplikasi, yang tetap melakukan verifikasi sendiri:

```sh
sq restore --file "state/backups/<nama-backup>.sqlite3"
sq queue
sq doctor
sq audit export --file state/recovery-restore.jsonl
```

Output success persis:

```text
Restore completed. Generation is paused; review namespace rotated; post-backup outcomes require reconciliation.
```

**Apa yang restore ubah:**

- Memegang process lock selama operasi, memverifikasi receipt hash, migration schema, dan integrity sebelum replacement.
- Membuat staged `restore.partial`, lalu mencatat pause reason `restore_reconciliation`, menaikkan restore epoch, dan mengganti review namespace dengan random 8 bytes/16 hex characters.
- Menandai restored drafts `reconciliation_required=1`; shared_reported tetap shared_reported, lifecycle lain menjadi blocked. Deliveries semuanya reconciliation-required dan uncertain. Sent parts tetap sent; parts lain selain canceled/failed menjadi uncertain.
- Membandingkan current incident drafts/deliveries/parts dengan snapshot. Row yang hanya ada sesudah backup ditulis sebagai `post_backup_entity` dengan backup_state null. Row yang ada di keduanya dicatat sebagai `post_backup_outcome_unknown`. Ini inventory uncertainty, bukan rekonstruksi lengkap content/review yang tidak pernah masuk backup.
- Mempertahankan current main DB/WAL/SHM di directory `state/backups/incident-<timestamp>-<random>/` dengan nama aslinya. File insiden itu bukan pasangan snapshot/receipt biasa dan tidak diperlakukan sebagai verified backup otomatis.
- Memakai marker `restore.pending` agar open/enqueue tidak melanjutkan saat replacement belum selesai, lalu menghapus marker itu hanya setelah sync/rename selesai.

6. Cek pause, review namespace baru, dan event restore. Event mencatat checksum backup, `snapshot_at` dari started_at receipt, unknown interval end, dan nama incident directory. Batas gap memakai snapshot start; jangan memakai file mtime sebagai waktu pasti semua review tersimpan.
7. Lanjut R18. Jangan mengirim ulang card lama atau mencoba membuka generation dengan menghapus reconciliation flags.

Jika proses mati di tengah restore, `restore.pending` memblokir Store::open dan enqueue. `restore.partial` yang tertinggal tanpa marker tetap membuat percobaan restore berikutnya ditolak, tetapi tidak sendiri memblokir normal open; jangan menganggap restart aman hanya karena tidak ada marker. Jangan menghapus marker/stage untuk mengabaikan keadaan setengah replacement. Pertahankan semua file dan minta integrator menilai apakah incident/staged/current DB sudah berpindah sebelum menyelesaikan operasi offline.

Jika state insiden tidak bisa dibaca/migration verify gagal, restore bisa berhenti saat inventory outcomes, sebelum replacement. Ini batas recovery CLI saat ini. Pilih binary yang kompatibel atau libatkan integrator pada R12/R13; tidak ada `--force` yang didokumentasikan kode.

**Verifikasi:** snapshot/receipt cocok, restore success/audit commit, previous DB recovery files dipertahankan, storage valid, dan generation paused. Ini keberhasilan **restore**, belum keberhasilan **resumed operation**. Reconciliation harus selesai secara benar dahulu.

Rujukan: [backup.rs](../../src/storage/backup.rs) `create`/`verify`/`restore`; [Store::open marker gate](../../src/storage/sqlite.rs); [enqueue marker gate](../../src/storage/repository.rs); [restore CLI output](../../src/app/commands.rs); [arsitektur §10.6](../ARCHITECTURE.md#106-backup-and-restore).

## R17 — Clock jump atau `clock_blocked`

**Kenali:** queue mencetak substring `clock blocked: true`; audit `clock_jump` mempunyai `admission_paused: true`. Regenerate bisa ditolak E36 `CLOCK_BLOCKED`; approve umumnya ditolak E35 `REVIEW_NOT_CURRENT_OR_INCOMPLETE`. Edit mendapat SP-CURRENT/AR-CURRENT violation, bukan passing currentness assertion.

`ClockWatch` membandingkan wall time dengan elapsed monotonic; selisih lebih dari lima menit memblokir. Saat startup, persisted last_healthy_tick yang lebih dari lima menit di masa depan juga memasang blocker. Restart saja tidak membuktikan clock benar.

**Aman:** tahan generation, minta admin membetulkan sinkronisasi jam host, lalu resume secara eksplisit. **Jangan:** mengubah waktu untuk menghindari daily cap/deadline, mengganti timestamp sumber agar fresh, atau menganggap doctor otomatis menyembuhkan clock. Currentness decisions tidak boleh dipaksakan saat jam belum dipercaya.

Urutan pemeriksaan:

```sh
sq queue
date -u '+%Y-%m-%dT%H:%M:%SZ'
sq audit export --file state/recovery-clock.jsonl
```

Cocokkan waktu dengan sumber waktu yang dipercaya lewat admin host. Tidak ada command SQ-Alpha untuk mengatur NTP/jam sistem. Selama blocked: scheduler admission dan model/market/metadata reservation tertahan; draft/import inbox ditunda; saved-candidate evaluation, expiry assertions, dan new Telegram sends juga tidak berjalan normal. Receiver dan pencatatan historical/reject disposition dapat tetap berjalan selama storage sehat.

Setelah jam host sudah benar dan controller masih hidup, antrekan:

```sh
sq generation resume
sq queue
sq doctor
```

Jika controller berhenti, antrekan resume terlebih dahulu lalu jalankan satu controller:

```sh
sq generation resume
sq run
```

Di terminal kedua:

```sh
sq queue
sq doctor
sq audit export --file state/recovery-clock.jsonl
```

Controller memproses resume, membersihkan clock/pause dan menyimpan tick sekarang jika tidak ada restore reconciliation. Ia tidak menghapus provider/Telegram blockers. Setelah resume, expiry/currentness dievaluasi lagi; beberapa jobs/drafts wajar menjadi expired karena waktu sebenarnya sudah lewat.

**Verifikasi:** clock blocked false setelah command processed, tidak ada clock_jump baru pada tick berikutnya, fresh metadata/source checks bisa berjalan, dan keputusan review memakai evidence yang masih valid. Jika blocker segera kembali, sinkronisasi belum stabil; jika reason restore_reconciliation, lanjut R18.

Rujukan: [ClockWatch/schedule gate](../../src/scheduler.rs), [persisted backward-clock detection](../../src/app/recovery.rs), [controller turn](../../src/app/controller.rs), [reserve_operation](../../src/retry.rs), [Resume/inbox clock gate](../../src/storage/repository.rs), [review currentness](../../src/telegram/review.rs), [send clock gate](../../src/telegram/deliver.rs).

## R18 — `generation resume` ditolak karena restore reconciliation

**Kenali:** queue reason `restore_reconciliation`, restored draft/delivery memiliki reconciliation_required, atau `generation resume` yang sudah diproses menghasilkan E47 `PREREQUISITE_BLOCKED`. CLI replay hasil command ditampilkan sebagai E04:

```text
NOT_READY: Work is blocked; inspect queue and service state.
```

`process_commands` menolak Resume jika ada draft `reconciliation_required=1` **atau** row `restore_reconciliation` dengan `resolved_at IS NULL`. Sent message terlihat atau package lokal lama tampak complete tidak menghapus kedua syarat itu.

**Aman:** pertahankan pause dan inventory outcomes; integrator harus mencocokkan state backup/incident dengan pesan visible dan self-report manusia. **Jangan:** menghapus restore rows/flags, memakai resume berkali-kali dengan request ID baru, menganggap `/found` sebagai restore completion, atau menyatakan semua post-backup entities gagal hanya karena absen dari snapshot.

Urutan inspeksi:

```sh
sq queue
sq doctor
sq audit export --file state/recovery-reconciliation.jsonl
```

Untuk draft yang memang ada di restored DB:

```sh
sq show 1
```

Read-only inventory untuk integrator, bila `sqlite3` tersedia:

```sh
sqlite3 -readonly -header -column /home/hatch/workspace/x/state/sq-alpha.sqlite3 'SELECT restore_epoch,entity_type,entity_id,backup_state,incident_state,reason,resolved_at FROM restore_reconciliation ORDER BY restore_epoch,entity_type,entity_id; SELECT id,current_revision,lifecycle,reconciliation_required FROM drafts WHERE reconciliation_required=1 ORDER BY id; SELECT id,draft_id,revision,state,reconciliation_required FROM outbox_deliveries WHERE reconciliation_required=1 ORDER BY id;'
```

Yang harus diselesaikan sebelum resume dinilai layak:

- Cocokkan backup snapshot interval dengan incident state dan delivery/review yang mungkin terjadi sesudah backup.
- Identifikasi part yang terbukti visible, hasil yang tetap unknown, serta actions manusia yang tidak ada di snapshot. Jangan mengarang review/sharing event yang hilang.
- Catat post_backup_entity yang tidak punya restored draft content; ID saja tidak merekonstruksi draft atau approval.
- Pastikan review namespace baru digunakan untuk alur review yang dipulihkan. Old Telegram replies/card payloads dengan namespace lama tetap ditolak.
- Selesaikan seluruh draft reconciliation flags dan unresolved inventory melalui pekerjaan recovery yang diperiksa integrator, sambil mempertahankan audit/incident files.

**Batas implementasi saat ini:** belum ada command CLI untuk menuntaskan restore reconciliation atau menerbitkan semua card baru hasil rekonsiliasi. Ini juga dinyatakan README. Karena itu playbook berhenti pada pause/inventory/escalation untuk kasus ini; tidak ada command `reconcile complete`, SQL update flags, atau auto-resend yang bisa direkomendasikan sebagai recovery terdukung.

Setelah integrator benar-benar menyelesaikan recovery yang diperlukan, command operasional lanjutannya adalah:

```sh
sq generation resume
sq queue
sq doctor
```

Controller harus memproses command itu; jika berhenti, jalankan satu `sq run` setelah integrator menyatakan state siap. Jangan memakai step ini sebelum reconciliation selesai.

**Verifikasi:** tidak ada draft reconciliation_required atau unresolved restore_reconciliation rows, generation resume diproses, queue tidak lagi reason restore_reconciliation, namespace/revision yang dipakai review benar, serta currentness/quotas/storage checks masih lolos. Jika hanya pause flag berubah tanpa inventory terjelaskan, recovery belum terbukti.

Rujukan: [restore inventory/namespace](../../src/storage/backup.rs), [Resume gate](../../src/storage/repository.rs), [delivery reconciliation gate](../../src/telegram/deliver.rs), [namespace/reply verification](../../src/telegram/review.rs), [README backup/restore](../../README.md#7-backup-dan-restore).

## Register pesan dan reason yang dicocokkan ke kode

Register ini memuat 54 diagnostic/error texts yang diverifikasi secara statis. Full CLI messages memakai prefix dari `AppError` Display; entry lain adalah exact code/reason atau exact diagnostic line pada surface yang disebutkan. State names dan contoh healthy output tidak dihitung sebagai error text. Operator tidak selalu melihat reason internal secara langsung di CLI; kolom surface menjelaskan tempat mencarinya.

| ID | Teks/code tepat | Producer dan surface |
| --- | --- | --- |
| E01 | `ALREADY_RUNNING: State is already running in another controller.` | [sqlite.rs](../../src/storage/sqlite.rs) `StateLock`/AppError mapping; CLI stderr. |
| E02 | `SCHEMA_UNSUPPORTED: Unknown schema version or changed migration checksum; use a compatible binary.` | [sqlite.rs](../../src/storage/sqlite.rs) Schema mapping; [migrations.rs](../../src/storage/migrations.rs)/[backup.rs](../../src/storage/backup.rs) dapat memicunya. |
| E03 | `STORAGE_FAILED: Local storage failed; no further external work can be dispatched.` | [sqlite.rs](../../src/storage/sqlite.rs) generic storage mapping; CLI stderr. |
| E04 | `NOT_READY: Work is blocked; inspect queue and service state.` | [sqlite.rs](../../src/storage/sqlite.rs) Blocked mapping; termasuk replay command rejected. |
| E05 | `VERSION_CONFLICT: The expected state version is no longer current.` | [sqlite.rs](../../src/storage/sqlite.rs) Conflict mapping; CLI stderr. |
| E06 | `QUEUE_FULL: Generation admission reached its configured queue or undecided-draft bound.` | [sqlite.rs](../../src/storage/sqlite.rs) QueueFull mapping; CLI stderr. |
| E07 | `Integration credentials: SECRET_MISSING.` | [commands.rs](../../src/app/commands.rs) `doctor`; code dari [config.rs](../../src/config.rs). |
| E08 | `Integration credentials: SECRET_INVALID.` | [commands.rs](../../src/app/commands.rs) `doctor`; code dari [config.rs](../../src/config.rs). |
| E09 | `Provider blocked: integration credentials are unavailable. Queued commands and saved candidates remain processable.` | [commands.rs](../../src/app/commands.rs) `run` stdout. |
| E10 | `NOT_READY: Telegram requires a bot token, private chat ID, and matching authorized_user_id in settings. Stored drafts and queued commands remain processable.` | [commands.rs](../../src/app/commands.rs) `run` stdout. |
| E11 | `Provider: live model/free eligibility and quota unverified. Generation: paused until live provider prerequisites pass.` | [commands.rs](../../src/app/commands.rs) `doctor` stdout. |
| E12 | `NOT_READY: Diagnostics found integration prerequisites that remain blocked or unverified.` | [commands.rs](../../src/app/commands.rs) doctor AppError/stderr. |
| E13 | `TRANSPORT_FAILED` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::Transport Display; [coarena.rs](../../src/providers/coarena.rs). |
| E14 | `REQUEST_TIMEOUT` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::Timeout Display; [coarena.rs](../../src/providers/coarena.rs). |
| E15 | `SERVICE_TRANSIENT` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::TransientService Display; [coarena.rs](../../src/providers/coarena.rs). |
| E16 | `BODY_INCOMPLETE` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::BodyIncomplete Display; adapter received-body failure. |
| E17 | `RATE_LIMITED` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::RateLimited Display; ordinary provider 429. |
| E18 | `DAILY_QUOTA_EXHAUSTED` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::DailyQuota Display; [coarena.rs](../../src/providers/coarena.rs) daily classification. |
| E19 | `AUTHENTICATION_FAILED` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::Authentication Display; provider 401/403. |
| E20 | `FREE_TIER_INELIGIBLE` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::FreeTierIneligible Display; provider 402/account gate. |
| E21 | `MODEL_UNAVAILABLE` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::ModelUnavailable Display; model availability. |
| E22 | `MODEL_SUBSTITUTED` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::ModelSubstituted Display; received candidate cannot become current. |
| E23 | `METADATA_UNKNOWN` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::MetadataUnknown Display; required live quota fields unknown. |
| E24 | `UNSUPPORTED_CAPABILITY` | [providers/mod.rs](../../src/providers/mod.rs) ProviderCode::UnsupportedCapability Display. |
| E25 | `TIMEOUT` | [Telegram client.rs](../../src/telegram/client.rs) request timeout code; persisted read/send result. |
| E26 | `TRANSPORT` | [Telegram client.rs](../../src/telegram/client.rs) request transport code; persisted read/send result. |
| E27 | `SERVICE_UNAVAILABLE` | [Telegram client.rs](../../src/telegram/client.rs) complete 5xx envelope code. |
| E28 | `MALFORMED_RESPONSE` | [Telegram client.rs](../../src/telegram/client.rs) malformed/truncated/unconfirmed envelope code. |
| E29 | `UNCONFIRMED_MESSAGE` | [Telegram client.rs](../../src/telegram/client.rs) returned message identity/text/destination mismatch. |
| E30 | `REJECTED` | [Telegram client.rs](../../src/telegram/client.rs) parsed `ok=false`; inspect http_status/failure classification. |
| E31 | `PRIVATE_RECIPIENT_REQUIRED` | [Telegram client.rs](../../src/telegram/client.rs) `setup` getChat recipient check. |
| E32 | `WEBHOOK_CONFLICT` | [Telegram client.rs](../../src/telegram/client.rs) `setup`; poll 409 may use REJECTED plus WebhookConflict classification. |
| E33 | `MALFORMED_UPDATES` | [Telegram client.rs](../../src/telegram/client.rs) `poll` array/count check. |
| E34 | `MALFORMED_UPDATE_ID` | [Telegram client.rs](../../src/telegram/client.rs) `poll` update-ID check. |
| E35 | `REVIEW_NOT_CURRENT_OR_INCOMPLETE` | [review.rs](../../src/telegram/review.rs) approve result reason; audit/command/Telegram response. |
| E36 | `CLOCK_BLOCKED` | [review.rs](../../src/telegram/review.rs) regenerate result reason. |
| E37 | `EVIDENCE_NOT_CURRENT` | [review.rs](../../src/telegram/review.rs) regenerate result reason. |
| E38 | `UNKNOWN_NAMESPACE_OR_REVISION_REPLY` | [review.rs](../../src/telegram/review.rs) no matching saved bot reply; Telegram inbox outcome. |
| E39 | `PART_REPLY_MISMATCH` | [review.rs](../../src/telegram/review.rs) found/resend exact-reply check. |
| E40 | `RESEND_BLOCKED` | [review.rs](../../src/telegram/review.rs) rejected Telegram resend prerequisite. |
| E41 | `SHARED_REQUIRES_READY_OR_VALID_HISTORICAL_TIME` | [review.rs](../../src/telegram/review.rs) shared result reason. |
| E42 | `The complete opportunity file is invalid; the active catalog was not changed.` | [commands.rs](../../src/app/commands.rs) opportunity parser wrapper; CLI prefix CONFIG_INVALID. |
| E43 | `Opportunity is revoked or its active source version changed.` | [opportunities.rs](../../src/sources/opportunities.rs) current_errors; SP/AR currentness reports. |
| E44 | `Verification must be within the past day and at most five minutes in the future.` | [opportunities.rs](../../src/sources/opportunities.rs) current_errors. |
| E45 | `The stored deadline has passed; select a current opportunity.` | [opportunities.rs](../../src/sources/opportunities.rs) current_errors. |
| E46 | `Announced supply is zero; this opportunity is ineligible.` | [opportunities.rs](../../src/sources/opportunities.rs) current_errors. |
| E47 | `PREREQUISITE_BLOCKED` | [repository.rs](../../src/storage/repository.rs) command rejection result after StoreError::Blocked, including restore resume refusal. |
| E48 | `PART_NOT_UNCERTAIN` | [review.rs](../../src/telegram/review.rs) found result reason. |
| E49 | `INVALID_PART_ID` | [review.rs](../../src/telegram/review.rs) malformed found/resend argument reason. |
| E50 | `REVIEW_PREREQUISITE_BLOCKED` | [review.rs](../../src/telegram/review.rs) Telegram review savepoint rejection. |
| E51 | `NOT_READY: Content worker disconnected; admission stopped.` | [controller.rs](../../src/app/controller.rs)/[workers.rs](../../src/app/workers.rs) worker disconnect AppError. |
| E52 | `NOT_READY: Content worker panicked; admission stopped.` | [controller.rs](../../src/app/controller.rs)/[workers.rs](../../src/app/workers.rs) worker panic AppError. |
| E53 | `NOT_READY: Unexpected worker result; admission stopped.` | [controller.rs](../../src/app/controller.rs) unexpected result AppError. |
| E54 | `Private state requires directory 0700 and files 0600.` | [sqlite.rs](../../src/storage/sqlite.rs) StoreError::Permissions internal Display; CLI biasanya E03. |

Provider Display codes di E13–E24 bisa tersimpan sebagai enum names di serialized candidates, misalnya `DailyQuota`, dan sebagai display text pada `metadata_result.error`. Queue terminal reason juga memakai FailureKind Debug, misalnya `Authentication`, `Timeout`, atau `Http(503)`. Cari surface yang tepat; jangan mengharapkan seluruh huruf besar Display code muncul pada semua file/output.

## Batas penyelesaian insiden

Tandai recovery selesai hanya berdasarkan state yang commit: storage/integrity valid, job/draft/revision yang tepat, confirmed delivery atau explicit uncertainty yang masih dicatat, dan review manusia yang sesuai. Log bahwa request dimulai, file copy ada, atau bot process hidup belum membuktikan ketiga hasil itu.

Panduan mengikuti command dan batas README. Klarifikasi istilah capacity “100 job belum mulai” ada pada O13 operator runbook: implementasi menghitung semua unresolved stages. Restore reconciliation yang belum memiliki CLI penyelesaian adalah batas implementasi yang juga sudah dijelaskan README; jangan menganggapnya permission prompt atau langkah otomatis yang menunggu konfirmasi operator.
