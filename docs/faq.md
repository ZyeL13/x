# SQ-Alpha 2.0 — FAQ buat zyel

FAQ ini buat lo yang mengoperasikan aplikasi tanpa perlu ngerti Rust. Perilaku di sini mengikuti README, runbook, handoff, dan kode yang tersedia pada 7 Desember 2026. Istilah teknis ada di [glossary](glossary.md); langkah insiden lengkap ada di [recovery playbook](runbook/recovery-playbook.md).

Semua contoh `sq` memakai shortcut dari README §2 atau operator runbook O01. Angka ID `1` cuma contoh: draft ID, job ID, delivery ID, dan part ID berbeda. Teks `<...>` adalah placeholder. Jalankan hanya command yang sesuai keputusan lo, lalu periksa hasil yang sudah diproses controller.

Catatan sumber: `ARCHITECTURE.md` adalah desain, sedangkan handoff mencatat tahap implementasi. `NOTES.md` yang dibaca berakhir pada Phase 6; belum ada handoff Phase 7 di sana. Untuk perilaku observability yang tersedia, FAQ mengikuti CLI dan kode saat ini. Perbedaan desain awal seperti callback buttons dan polling 10/20 detik tidak dipakai sebagai petunjuk operasional.

## Mulai pakai

### Q001. Sebenarnya aplikasi ini ngapain?

SQ-Alpha mengambil observasi market publik atau membaca peluang yang sudah lo verifikasi, lalu menyiapkan draft X. Draft yang lolos validator dikirim ke Telegram pribadi untuk lo baca, ubah, dan putuskan. Sesudah approve, lo sendiri yang copy dan publikasi di X.

Data market diambil ketika pekerjaan draft memerlukannya. Peluang airdrop/free mint berasal dari file input manusia; aplikasi tidak mencari peluang sendiri.

**Rujukan:** [README pembuka, §4, §5](../README.md); [ARCHITECTURE §1](ARCHITECTURE.md#1-purpose-and-binding-boundaries).

### Q002. Gue harus belajar Rust buat pemakaian harian?

Operasi harian memakai binary `sq-alpha` melalui shortcut `sq`. Rust dan C compiler diperlukan untuk build awal; lo tidak perlu mengedit source untuk meminta draft, review, export, atau backup. README menyebut Rust 1.100.1 sebagai toolchain build.

Kalau terminal baru belum mengenali `sq`, definisikan shortcut persis seperti README §2 atau O01. Shortcut itu fungsi shell per terminal, bukan command global yang otomatis terpasang.

**Rujukan:** [README §2, §9](../README.md); [Operator O01](runbook/operator-runbook.md).

### Q003. Bedanya format dan lane apa?

Format menentukan bentuk tulisan: `short` untuk Short Post, `article` untuk tulisan panjang. Lane menentukan sumber: `market` untuk observasi Binance, `opportunity` untuk satu peluang terverifikasi. Lo bisa memakai keempat kombinasi itu.

Short dan Article punya plan, renderer, serta validator sendiri. Article bukan short yang dipanjangkan, dan batas 280 karakter short tidak diterapkan ke Article.

**Rujukan:** [README §3, §4, §9](../README.md); [NOTES Phase 4 editorial engine](../NOTES.md#phase-4-editorial-engine).

### Q004. Akun dan akses apa yang perlu disiapkan?

Siapkan akun Telegram pribadi, bot dari `@BotFather`, bot token, chat ID pribadi, serta Coarena API key. Model yang dipakai tetap `gpt-6-luna`. Akses privat dimasukkan sendiri melalui mekanisme setup README; jangan taruh nilainya di catatan insiden atau command yang akan dibagikan.

Market memakai endpoint publik Binance tanpa API key exchange. Aplikasi tidak memerlukan kredensial X untuk mengirim draft ke Telegram; publikasi lo lakukan sendiri.

**Rujukan:** [README §1, §10](../README.md); [ARCHITECTURE §2.5](ARCHITECTURE.md#25-market-source-decision).

### Q005. Chat ID sama authorized user itu harus bagaimana?

Pakai chat ID akun pribadi berupa angka positif. Di `config/settings.json`, `telegram.authorized_user_id` harus angka yang sama, tanpa tanda kutip. Buka bot buatan lo di Telegram dan tekan Start supaya bot bisa berkomunikasi dengan akun itu.

Review Telegram memeriksa chat dan pengirimnya. Grup, channel, serta beberapa reviewer bukan kontrak operasional versi ini. Perubahan konfigurasi baru dibaca setelah controller dihentikan dengan rapi dan dijalankan lagi.

**Rujukan:** [README §1](../README.md); [NOTES Phase 6 Telegram integration](../NOTES.md#phase-6-telegram-integration).

### Q006. Kalau key belum lengkap, aplikasinya sama sekali nggak bisa dipakai?

Perintah lokal seperti `queue`, `show`, `export`, `metrics`, audit export, backup, dan restore tetap tersedia setelah init, selama state valid dan prasyarat operasinya terpenuhi. Command bisa diantrekan, dan kandidat model yang sudah tersimpan bisa diproses tanpa meminta model lagi.

Generate baru menunggu provider siap. Telegram yang belum dikonfigurasi menahan delivery/review Telegram; approve lewat CLI tetap memerlukan paket review lengkap. `doctor` bisa exit 3 karena integrasi belum siap.

**Rujukan:** [README §1](../README.md); [Recovery R08, R09](runbook/recovery-playbook.md).

### Q007. Urutan setup pertama apa?

Ikuti build dan shortcut pada README §2, siapkan akses sesuai §1, lalu jalankan `sq init` dan `sq doctor`. `init` membuat state privat serta jadwal awal. Setelah itu hidupkan satu `sq run` agar preflight integrasi berjalan; ulangi `sq doctor` dari terminal kedua setelah hasilnya tersimpan.

`doctor` membaca kondisi lokal dan hasil integrasi tersimpan. Ia tidak membuat completion atau melakukan probe jaringan baru, jadi hasil `unverified` sesaat setelah init memang belum membuktikan integrasi gagal.

**Rujukan:** [README §1–§3](../README.md); [Operator O02, O03](runbook/operator-runbook.md).

### Q008. Kalau gue jalankan init lagi, settings lama diganti?

README menyatakan konfigurasi yang sudah ada dipertahankan. Implementasi hanya menulis settings skeleton jika file belum ada, lalu membuka storage dan menginisialisasi jadwal sesuai kondisi database. Init memerlukan lock state yang sama dengan controller.

Init bukan prosedur reset database rusak. Kalau storage sebelumnya bermasalah, simpan bukti dan ikuti recovery; jangan menjadikan init sebagai cara mengosongkan state atau melewati schema mismatch.

**Rujukan:** [README §2](../README.md); [kode `initialize`](../src/app/commands.rs); [Recovery R05, R12](runbook/recovery-playbook.md).

### Q009. Setup pertama pasti selesai berapa menit?

Belum ada jawaban terverifikasi — tanya koordinator

**Rujukan pemeriksaan:** [README §1–§2](../README.md); [Operator O01–O03](runbook/operator-runbook.md). Sumber ini menjelaskan langkah dan prasyarat tanpa hasil pengukuran durasi setup.

### Q010. Akun X gue pasti bisa menerbitkan native Article?

Belum ada jawaban terverifikasi — tanya koordinator

**Rujukan pemeriksaan:** [Research — What this repository means by Article](research/x-article-best-practices.md#what-this-repository-means-by-article). Format Article aplikasi tidak menetapkan entitlement fitur akun X.

## Pemakaian harian dan keputusan review

### Q011. Rutinitas paling masuk akal tiap pagi apa?

Periksa `sq queue`, `sq doctor`, `sq metrics`, dan `sq schedule list`. Baca pause reason, clock flag, service blocker, job due/expiry, dan uncertain delivery sebelum menambah permintaan. Kalau controller belum hidup dan state sehat, jalankan satu `sq run` di terminal utama.

Terminal kedua dipakai untuk inspeksi dan command. Sekadar melihat proses hidup atau pause false belum membuktikan provider, storage, dan Telegram semuanya siap.

**Rujukan:** [README §3, §6](../README.md); [Operator O02, O03](runbook/operator-runbook.md).

### Q012. Gimana minta draft sekarang tanpa menunggu jadwal?

Pilih `sq draft --format short --lane market` atau `sq draft --format article --lane market`. Keduanya command berbeda; jalankan hanya format yang lo butuhkan. Untuk opportunity, tambahkan `--lane opportunity --opportunity <id-aktif>` setelah katalog yang benar diimport.

Permintaan masuk antrean lebih dahulu. Controller mengambil evidence, meminta plan model, memvalidasi, lalu menyimpan revision dan paket Telegram jika lolos. Satu permintaan tidak berarti langsung ada draft valid.

**Rujukan:** [README §3–§4](../README.md); [Operator O04, O17](runbook/operator-runbook.md).

### Q013. Nomor di queue bisa langsung dipakai buat show?

`queue` mencetak job ID, sedangkan `show`, `review`, dan `export` memakai draft ID. Ambil draft ID/revision dari kartu Telegram atau cocokkan event job dan validation dalam audit. Angka yang kebetulan sama tidak membuktikan kedua ID menunjuk entitas yang sama.

Gunakan `sq show <draft-id>` untuk membaca revision, lifecycle, copy, dan sumber. Job yang gagal sebelum revision valid mungkin belum punya draft yang bisa ditampilkan.

**Rujukan:** [README §3, §6](../README.md); [Operator O04, O18](runbook/operator-runbook.md).

### Q014. Output pending dan exit 0 berarti draft sukses?

Artinya command sudah diterima atau tersimpan, belum tentu efek akhirnya sukses. Controller masih harus memproses request; hasilnya dapat blocked, conflict, atau gagal. Periksa `show` dan audit untuk keputusan review, serta `queue` untuk tahap job.

Bedakan command admitted, job selesai menyimpan revision valid, paket delivered, dan manusia approve. Keempatnya kejadian berbeda. Tidak ada satu pesan pending yang membuktikan seluruh rangkaian itu selesai.

**Rujukan:** [README §3, §6](../README.md); [Operator O01, O04](runbook/operator-runbook.md).

### Q015. Terminal putus setelah submit; perlu kirim command baru?

Ulangi payload yang sama memakai `--request-id` yang sama jika lo sudah menetapkan dan menyimpan identitasnya. Command inbox mengambil request lama, bukan membuat permintaan kedua. Request ID baru berarti pekerjaan baru; payload berbeda juga perlu ID baru.

Contoh penempatan flag ada di O04: `sq --request-id "<request-id-asli>" draft --format short --lane market`. Kalau permintaan aslinya review atau import, ulangi command asli itu, bukan contoh draft.

**Rujukan:** [README §3](../README.md); [Operator O01, O04](runbook/operator-runbook.md); [Recovery R04](runbook/recovery-playbook.md).

### Q016. Draft biasanya muncul di Telegram seperti apa?

Urutannya review card, copy message atau beberapa bagian Article, lalu controls/checklist terakhir. Review card menjelaskan sumber, waktu evidence, batas currentness, dan identitas delivery/part. Semua envelope punya header namespace, draft, revision, dan nomor part.

Baca seluruh body sesuai urutan, bukan cuma preview pesan pertama. Draft mencapai `awaiting_review` setelah paket lengkap terkonfirmasi; berhasil mengirim satu bagian belum membuat draft siap approve.

**Rujukan:** [README §5](../README.md); [Operator O05](runbook/operator-runbook.md); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration).

### Q017. Cara approve yang benar apa?

Reply `approve` ke pesan bot revision yang sedang lo baca, atau gunakan `sq review <draft-id> --revision <n> --ready`. Lo menyatakan voice cocok, makna sesuai sumber, tidak ada hype/prediksi/nasihat finansial, dan tulisan masih timely.

Approve memerlukan revision current, paket lengkap, jam tepercaya, serta pengecekan validator/currentness yang lolos. Tunggu command diproses dan cari state `ready`; CLI tidak menyediakan jalan pintas melewati paket Telegram yang belum lengkap.

**Rujukan:** [README §5](../README.md); [Operator O06](runbook/operator-runbook.md); [kode `Action::Approve`](../src/telegram/review.rs).

### Q018. Setelah approve, apa yang terjadi?

State menjadi `ready`, yaitu siap lo salin. Export copy dan provenance lewat `sq export <draft-id> --revision <n> --file state/copy.txt --provenance-file state/copy.sources.json`, atau ambil body Telegram berurutan tanpa review header.

Periksa hasil paste dan publikasi sendiri di X. Sesudah benar-benar dibagikan, reply `shared` atau pakai `review --shared` untuk mencatat `shared_reported`. Aplikasi tidak melihat apakah publikasi di X berhasil.

**Rujukan:** [README §5, §10](../README.md); [Operator O10](runbook/operator-runbook.md).

### Q019. Kalau draft nggak cocok, reject bagaimana?

Reply `reject <alasan>` ke pesan bot terkait. Alternatifnya `sq review <draft-id> --revision <n> --reject --reason "Sudah tidak relevan"`. Alasan spesifik membantu investigasi: misalnya komentar terasa seperti prediksi atau scope sumber meluas.

Reject menyimpan keputusan dan riwayat; kandidat serta evidence tidak dihapus. Jika butuh alternatif, pilih regenerate saat evidence masih fresh, atau draft baru ketika perlu data baru.

**Rujukan:** [README §5](../README.md); [Operator O07, O09](runbook/operator-runbook.md).

### Q020. Edit itu kirim bagian yang berubah atau seluruh tulisan?

Kirim seluruh replacement text. Di Telegram, reply `edit` lalu teks lengkap; CLI menerima `sq edit <draft-id> --revision <n> --text "<seluruh-teks-pengganti>"`. Jangan menyertakan review header Telegram sebagai body.

Lo bisa mengubah commentary, tetapi kalimat fakta harus tetap persis terhadap ledger. Pair/project, angka, tanda, unit, waktu, qualifier gas, dan link resmi tidak boleh diganti sesuka hati. Fakta baru memerlukan input terverifikasi atau snapshot baru.

**Rujukan:** [README §5](../README.md); [Operator O08](runbook/operator-runbook.md).

### Q021. Edit Article panjang paling enak lewat mana?

Gunakan `sq export <draft-id> --revision <n> --editable --file state/edit.txt`, edit di editor, lalu submit `sq edit <draft-id> --revision <n> --file state/edit.txt`. Pertahankan envelope `# ` judul, heading `## `, dan `## Penutup` dari export.

Dalam tiap bagian, prose paragraphs mendahului factual blocks. Pertahankan paragraf fakta byte-for-byte; references dirakit ulang dari ledger. Marker envelope adalah format file edit, bukan markup yang otomatis ikut ke copy final.

**Rujukan:** [README §5](../README.md); [Operator O08](runbook/operator-runbook.md); [ARCHITECTURE §9](ARCHITECTURE.md#9-human-adjustments-and-revision-semantics).

### Q022. Kalau edit ditolak, draft lama ikut rusak?

Proposal edit dan validation report tetap tercatat, tetapi current revision sebelumnya tetap aktif. Baca offending span/rule pada respons atau audit `human_review`, lalu perbaiki proposal. `show` tetap menampilkan revision aktif yang valid, bukan proposal gagal sebagai copy baru.

Proposal gagal juga memakai nomor revision dalam history. Karena itu nomor revision valid berikutnya tidak harus tepat satu lebih besar dari current revision yang sedang terlihat; selalu ambil nomor terbaru dari state.

**Rujukan:** [README §5](../README.md); [Operator O08](runbook/operator-runbook.md); [kode `Action::Edit`](../src/telegram/review.rs).

### Q023. Draft yang sudah ready masih bisa diedit?

Bisa selama prasyarat edit masih lolos. Kode menolak edit untuk lifecycle `rejected`, `shared_reported`, atau `superseded`; `ready` tidak masuk daftar itu. Edit tetap dicek dengan delivery currentness, yang bisa lebih ketat daripada window approve.

Edit lolos membuat revision baru, mengembalikan alur ke delivery/review, dan approval lama tidak diwariskan. Pesan lama yang sudah terkirim tetap punya history. Kalau lo mengubah teks langsung di X, perubahan itu tidak menjadi revision aplikasi.

**Rujukan:** [kode `Action::Edit`](../src/telegram/review.rs); [Operator O08, O10](runbook/operator-runbook.md).

### Q024. Regenerate itu ambil data market terbaru?

Regenerate membuat linked job dengan immutable evidence yang sama. Mengantrekan regenerate belum memakai model POST; saat dispatch, budget model biasa berlaku. Market evidence harus masih memenuhi generation freshness 15 menit, bukan window ready yang lebih panjang.

Kalau muncul `EVIDENCE_NOT_CURRENT`, minta draft baru. Replacement yang gagal tidak menghapus draft valid lama; draft undecided baru superseded setelah replacement berbeda yang valid berhasil commit. Ready/shared history tetap disimpan, tanpa approval otomatis untuk replacement.

**Rujukan:** [README §5](../README.md); [Operator O09](runbook/operator-runbook.md); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration).

### Q025. Kalau gue melewatkan sehari, semua draft kemarin dikejar?

Scheduler hanya mengejar slot terbaru per schedule yang terlambat paling lama 30 menit. Slot lebih tua menjadi `skipped_missed`; tidak ada banjir commentary market hari sebelumnya. Jadwal juga tidak mengisi waktu sebelum activation awalnya.

Draft/job lama dievaluasi expiry dan currentness lagi. Market short punya lifetime job 30 menit, Article 6 jam; itu berbeda dari umur sebelum ready. Kalau data sudah usang, minta pekerjaan fresh sesuai budget.

**Rujukan:** [Operator O15](runbook/operator-runbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery); [ARCHITECTURE §11](ARCHITECTURE.md#11-scheduler-specification).

## Uang, allowance, dan batas

### Q026. Aplikasi ini gratis berapa dolar per hari?

Tidak ada angka allowance dolar universal yang dijanjikan repo. Kelayakan gratis dan quota Coarena bergantung akun serta metadata live; harga katalog nol saja tidak membuktikan akses gratis. Aplikasi mensyaratkan akun free eligible tanpa funded credit balance sebelum generation.

Jadi baca `doctor`, queue service state, dan metadata terkini. Cost yang tidak dilaporkan tetap unknown. Batas lokal delapan request juga bukan bukti akun pasti mengizinkan delapan request atau biaya total operasional mesin nol.

**Rujukan:** [README §1](../README.md); [Operator O13](runbook/operator-runbook.md); [kode `doctor`](../src/app/commands.rs).

### Q027. Cap delapan itu delapan draft atau delapan request model?

Maksimal delapan completion POST attempts per hari UTC pada konfigurasi default. Ini satu budget lintas job, format, dan lane. Satu draft bisa memerlukan lebih dari satu request karena retry atau repair, jadi delapan attempts tidak menjamin delapan draft jadi.

Settings bisa menurunkan cap. Per job masih ada batas tiga POST, dua candidate-producing responses, dan satu editorial repair; batas mana pun yang tercapai lebih dahulu tetap mengikat.

**Rujukan:** [README §3](../README.md); [Recovery R06–R07](runbook/recovery-playbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q028. Request gagal atau respons hilang tetap menghabiskan cap?

Iya. Reservation disimpan sebelum dispatch, dan kegagalan, repair, in-flight attempt, serta `outcome_unknown` tetap dihitung. Respons yang tidak pernah tersimpan bukan alasan untuk menganggap provider tidak bekerja atau quota gratis kembali.

Restart, retry pengganti, atau mengulang command tidak menghapus pemakaian hari itu. Metadata GET dihitung terpisah dari completion POST dan punya spacing/backoff sendiri.

**Rujukan:** [README §3, §8](../README.md); [Recovery R02, R07](runbook/recovery-playbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q029. Enqueue, edit manual, reject, dan approve ikut memakai model?

Enqueue regenerate sendiri belum membuat model attempt. Edit manusia menyimpan proposal/report tanpa memalsukan model POST atau menghabiskan provider quota. Approve/reject adalah keputusan review yang memeriksa state dan bukti tersimpan.

Budget model dipakai ketika pekerjaan yang membutuhkan completion mencapai reservation/dispatch. Repair dan regenerate yang benar-benar dijalankan tetap memakai budget biasa; jangan menyamakan banyak command pending dengan jumlah request model yang sudah terjadi.

**Rujukan:** [NOTES Phase 6, paragraf regeneration dan migration 3](../NOTES.md#phase-6-telegram-integration); [kode review actions](../src/telegram/review.rs).

### Q030. Apa yang terjadi begitu cap lokal habis?

Dispatch model baru tertahan sampai budget tersedia; ini belum tentu provider down. Slot yang menunggu capacity/budget dapat berstatus `deferred_capacity` sampai cutoff 30 menit, lalu skipped jika tetap tidak bisa admitted. Job yang sudah admitted juga bisa expired sebelum reset.

Review dan pembacaan copy tersimpan masih berguna selama prasyarat lain sehat. Menambah draft berulang, mengubah jam, atau restart tidak membuat reservation lama hilang.

**Rujukan:** [Operator O13, O15](runbook/operator-runbook.md); [Recovery R07](runbook/recovery-playbook.md).

### Q031. Hari budget itu WIB atau UTC?

Budget lokal mengikuti hari UTC; pergantian 00:00 UTC sama dengan 07:00 WIB. Jadwal editorial tampil WIB, jadi jam jadwal dan batas hari model jangan disamakan. Reset provider bisa berbeda dari reset lokal.

Jika waktu reset provider tidak diketahui, fallback menunggu hari UTC berikutnya pukul 00:05, yaitu 07:05 WIB. Tetap baca `blocked_until` yang tersimpan; server minimum dan expiry job juga berlaku.

**Rujukan:** [README §3, §8](../README.md); [Operator O13](runbook/operator-runbook.md); [Recovery R07](runbook/recovery-playbook.md).

### Q032. Model bertarif katalog nol pasti boleh dipakai?

Belum tentu. Repo membedakan harga katalog dengan free eligibility akun, quota, model availability, dan funded credit balance. Metadata yang hilang atau bentuk quota yang tidak dikenal tidak boleh dibaca sebagai unlimited.

Model aplikasi harus `gpt-6-luna`. Jika model atau free contract tidak lolos, generation tertahan sampai penyebabnya dibereskan; tidak ada fallback otomatis ke model lain untuk mengakalinya.

**Rujukan:** [README §1](../README.md); [Recovery R08](runbook/recovery-playbook.md); [NOTES Phase 2 and Phase 3 implementation notes](../NOTES.md).

### Q033. Kalau akun Coarena gue punya credit berbayar, aman dianggap tetap free?

Tidak ada free-only charge guarantee untuk akun berbayar. Diagnostic aplikasi menyebut generation memerlukan confirmed free eligibility tanpa funded credit balance. Perbaiki konfigurasi akun sesuai kontrak itu, lalu tunggu preflight yang memenuhi prasyarat.

Harga nol pada satu katalog atau nilai cost kosong pada respons tidak membuktikan tidak ada charge. Simpan perbedaan antara angka yang provider laporkan dan cost yang unknown.

**Rujukan:** [kode `doctor`](../src/app/commands.rs); [Recovery R08](runbook/recovery-playbook.md); [ARCHITECTURE §4](ARCHITECTURE.md#4-configuration-defaults-and-operator-contracts).

### Q034. Apa yang tidak akan dibeli aplikasi otomatis?

Aplikasi tidak membeli credits, meminta kenaikan limit provider, mendaftar paket lain, atau mengganti ke paid model. Tidak ada paid Telegram broadcast maupun tindakan wallet, sign, mint, atau order exchange dalam alur ini.

Kalau opportunity bertanda `gas_only`, copy tetap mengatakan pengguna membayar gas. Itu penjelasan biaya peluang, bukan izin aplikasi membelanjakan gas atau bukti peluang aman/berhasil diklaim.

**Rujukan:** [README §4, §10](../README.md); [ARCHITECTURE §4, §5.3, §13.1](ARCHITECTURE.md); [Operator O17](runbook/operator-runbook.md).

### Q035. Token allowance itu sama dengan jatah request harian?

Beda. Output allowance membatasi ukuran keluaran yang diminta per completion: default short 4.096 tokens dan Article 8.192 tokens. Account/model cap dapat menurunkan effective allowance yang dicatat; itu tidak mengubah kewajiban output lengkap dan lolos validator.

Cap delapan menghitung attempts, bukan tokens. Respons truncated, finish length, kosong, atau reasoning-only tidak boleh diselamatkan jadi draft normal. Reduced allowance juga bukan sertifikat bahwa kualitas live sudah terbukti.

**Rujukan:** [settings `generation`](../config/settings.json); [NOTES Phase 2–3, Phase 4](../NOTES.md); [ARCHITECTURE §6.2](ARCHITECTURE.md#62-coarena-wire-contract).

### Q036. Batas antrean lain apa yang perlu gue jaga?

Default cap draft undecided adalah 20, termasuk `ready` yang belum diberi disposition lanjut. Default cap job adalah 100. Runbook memperjelas sebutan README “belum mulai”: kode capacity juga menghitung unresolved jobs yang sedang bekerja atau blocked, bukan hanya stage `queued`.

Saat `QUEUE_FULL`, selesaikan backlog review/delivery dan biarkan jobs maju. Jangan mengandalkan gauge pending CLI sebagai jumlah seluruh capacity, dan jangan menghapus history/counter untuk membuka ruang.

**Rujukan:** [README §3, §8](../README.md); [Operator O13, O19](runbook/operator-runbook.md); [kode `capacity`](../src/storage/repository.rs).

## Angka, sumber, dan kepercayaan

### Q037. Angka harga dan volume diambil dari mana?

Dari data publik Binance untuk pair yang dikonfigurasi, default BTCUSDT, ETHUSDT, SOLUSDT. Adapter menyimpan fields sumber dan memeriksa bentuk, nilai, rolling window, serta waktunya. Pengambilan terjadi saat job membutuhkan data, bukan polling market terus-menerus.

Request identik yang valid bisa memakai cache 60 detik; GET starts tetap berjarak minimal satu menit. Label angka tetap pair di Binance dengan quote USDT dan observation time yang terikat snapshot.

**Rujukan:** [README pembuka, §3, §10](../README.md); [Operator O04](runbook/operator-runbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q038. Kenapa ditulis USDT dan Binance, bukan USD atau harga seluruh market?

Itu batas bukti yang benar-benar diambil. Mengganti USDT dengan USD mengubah unit; menyebut volume Binance sebagai volume global memperluas klaim. Snapshot satu venue tidak membuktikan market cap, konsensus seluruh exchange, atau penyebab harga bergerak.

Pertahankan pair, venue, unit, tanda, dan waktu pada factual frame. Commentary yang menyimpulkan “seluruh market” dari angka itu tetap harus lo tolak meski kalimat angkanya sendiri masih persis.

**Rujukan:** [README §10](../README.md); [Operator O12](runbook/operator-runbook.md); [Research — Source labels and credibility failures](research/x-article-best-practices.md#source-labels-and-credibility-failures).

### Q039. Model menulis angka publikasinya sendiri?

Model diminta menghasilkan `ShortPlan` atau `ArticlePlan`, berisi commentary dan rujukan ke factual frames. Renderer lokal memasukkan kalimat/paragraf fakta lengkap dari fact ledger. Bukan cuma digitnya yang dilacak: subjek, unit, tanda, window, sumber, dan waktu juga ikut terikat.

Commentary model tidak boleh membuat numeric literal, number words, tanggal, persentase, atau link baru. Validator memeriksa kembali source map dan exact rendering, bukan percaya daftar sumber yang dikarang model.

**Rujukan:** [NOTES Phase 4](../NOTES.md#phase-4-editorial-engine); [ARCHITECTURE §7.1](ARCHITECTURE.md#71-shared-factual-building-blocks-separate-compositions).

### Q040. Kenapa evidence lama tidak diperbarui diam-diam?

Snapshot dan ledger immutable membuat lo bisa menelusuri persis fakta yang dipakai suatu attempt/revision. Jika data baru menggantikan angka di bawah draft lama, audit tidak lagi menjelaskan kenapa teks itu dulu lolos. Refresh evidence harus menjadi snapshot atau pekerjaan baru.

Karena itu regenerate tetap memakai evidence lama, sedangkan draft market baru bisa mengambil observasi baru. Public endpoint yang dibuka besok juga bukan arsip harga saat draft dibuat; bytes snapshot tersimpan yang menjaga jejaknya.

**Rujukan:** [NOTES Phase 4, Phase 6](../NOTES.md); [Research — Source labels and credibility failures](research/x-article-best-practices.md#source-labels-and-credibility-failures).

### Q041. Angkanya kelihatan benar, kenapa tetap bisa ditolak?

Nilai yang benar untuk satu pair bisa salah untuk pair, unit, tanda, window, atau waktu lain. Kalimat baru yang menggeser konteks tidak lolos hanya karena digitnya ada di sumber. Periksa `SP-FACTS`/`SP-NUMBERS` atau `AR-PROVENANCE`/`AR-NUMBERS` pada report.

Input juga bisa ditolak sebelum model: harga tidak valid, pair hilang, data inconsistent, atau timestamp stale/future. Jangan mengganti data hilang dengan nol atau menganggap error schema adalah angka market yang sah.

**Rujukan:** [kode ShortPostValidator](../src/editorial/short/validate.rs); [kode ArticleValidator](../src/editorial/article/validate.rs); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q042. Kalau angka gue tulis pakai kata, bisa lolos?

Numeric scanner juga menolak number words pada authored commentary, termasuk kata bilangan Indonesia/Inggris dan beberapa slang. Menulis jumlah dengan huruf tidak memberi provenance baru. Rule yang relevan `SP-NUMBERS` dan `AR-NUMBERS`.

Nama proyek yang memang mengandung digit masuk sebagai trusted source segment, bukan alasan untuk mengetik angka bebas di commentary. Biarkan fakta dirender dari ledger dan gunakan komentar untuk menjelaskan batas pembacaan tanpa menambah kuantitas.

**Rujukan:** [kode ShortPostValidator](../src/editorial/short/validate.rs); [kode ArticleValidator](../src/editorial/article/validate.rs); [ARCHITECTURE §8.4](ARCHITECTURE.md#84-phrase-policy-and-the-human-semantic-gate).

### Q043. Boleh merapikan angka dengan rounding, k/m/b, atau hitung rasio sendiri?

Kontrak sekarang mempertahankan exact decimal sumber, hanya menormalkan nol belakang yang tidak mengubah nilai. Model tidak diberi izin membuat pembulatan, singkatan kuantitas, persentase baru, rasio, countdown, atau forecast. Kalau short terlalu panjang, kurangi commentary atau pilih bentuk yang sesuai, bukan mengubah angka.

Edit manusia pun memakai ledger dan validator yang sama. Perubahan unit/tanda/waktu tidak dianggap edit gaya, dan akan berhadapan dengan provenance/numbers rules.

**Rujukan:** [README §5, §10](../README.md); [Research — What to omit](research/x-article-best-practices.md#what-to-omit); [ARCHITECTURE §5.2](ARCHITECTURE.md#52-market-acquisition).

### Q044. Validation failed itu artinya aplikasi error atau draft salah?

Artinya kandidat/proposal tidak memenuhi satu atau lebih acceptance rules yang dapat diperiksa. Report menyimpan validator/version, hash, waktu, measured counts, rule ID, span, dan penjelasan. Kegagalan bisa schema, panjang, voice, sumber, currentness, atau provenance; baca report sebelum memilih tindakan.

Candidate dan failed report tetap disimpan. Hanya kegagalan schema/style/length tertentu yang repairable; quality failure bukan alasan mengirim kandidat invalid sebagai draft normal.

**Rujukan:** [NOTES Phase 4](../NOTES.md#phase-4-editorial-engine); [kode kedua validator](../src/editorial/short/validate.rs); [ArticleValidator](../src/editorial/article/validate.rs).

### Q045. Bisa force approve atau override draft yang gagal validator?

Tidak ada jalur override yang didokumentasikan. Approval memeriksa passing revision, complete delivery, currentness, dan validator kembali. Failed candidate bukan copy yang boleh masuk Telegram sebagai draft normal; edit manusia juga wajib lolos format validator.

Perbaiki commentary/input sesuai report, regenerate bila evidence masih layak, atau minta draft baru dari bukti fresh. Kalau aturan tampak keliru, bawa report ke integrator; jangan mengubah database untuk memaksa `ready`.

**Rujukan:** [README §5](../README.md); [Operator O06, O08](runbook/operator-runbook.md); [kode `Action::Approve`](../src/telegram/review.rs).

### Q046. SP-SCHEMA mengecek apa?

`SP-SCHEMA` memeriksa kontrak khusus `ShortPlan`: schema/version, known factual frame, required fields, dan tidak ada placeholder/candidate tambahan yang belum resolved. Raw response yang tidak dapat diparse punya schema report; potongan JSON tidak diselamatkan sebagai teks jadi.

Jadi respons model yang panjang dan terdengar lancar belum tentu kandidat usable. Parser/renderer memerlukan plan yang benar sebelum rule panjang dan fakta dapat dinilai secara lengkap.

**Rujukan:** [kode ShortPostValidator — `schema_failure`, `validate`](../src/editorial/short/validate.rs); [NOTES Phase 4](../NOTES.md#phase-4-editorial-engine).

### Q047. Batas Short Post persisnya apa?

`SP-LENGTH` mensyaratkan nonempty copy, maksimal 280 Unicode scalar values dan maksimal 280 conservative X units. Link resmi, spasi, serta newline ikut dihitung; review card tidak. URL dikenai minimal 23 units atau panjang aslinya jika lebih besar.

`SP-SENTENCES` memeriksa 1–3 kalimat, tiap kalimat maksimal 32 kata. Factual frame tetap di depan dan official opportunity URL pada baris terakhir. Policy ini konservatif, jadi bukan parser lengkap semua teks yang mungkin diterima X.

**Rujukan:** [kode ShortPostValidator](../src/editorial/short/validate.rs); [Operator — Contoh Short Post yang terikat fixture](runbook/operator-runbook.md); [ARCHITECTURE §8.1–§8.2](ARCHITECTURE.md).

### Q048. Voice, karakter, dan emoji short dibatasi bagaimana?

`SP-VOICE` memerlukan standalone “gue” serta menolak pola seperti formal first person, hype, advice, forecast, penekanan all caps, seruan, dan punctuation berulang. `SP-CHARSET` membatasi copy pada printable ASCII dan emoji allowlist, tanpa markup/mentions/hashtags buatan.

`SP-EMOJI` mengizinkan maksimal satu dari 🙂 🤔 👀 📝 🔎 🌱 melalui identifier plan, di luar fakta/URL. Masing-masing dihitung dua X units. Tidak memakai emoji juga valid; suara alami tetap perlu review manusia.

**Rujukan:** [kode ShortPostValidator](../src/editorial/short/validate.rs); [Operator — Contoh Short Post yang terikat fixture](runbook/operator-runbook.md).

### Q049. Rule short mana yang menjaga link, waktu, dan duplikasi?

`SP-LINKS` membatasi opportunity copy ke exact official URL tersimpan; commentary tidak boleh membuat link/domain sendiri. `SP-CURRENT` memeriksa umur snapshot, active opportunity version, verifikasi, serta deadline sesuai tahap. `SP-DUPLICATE` menahan copy hash yang sudah delivered pada format/lane yang sama.

Deduplikasi otomatis berbeda dari explicit human resend yang diaudit. Mengganti pembagian Telegram atau menekan regenerate bukan izin mengirim copy identik lagi tanpa keputusan delivery yang tepat.

**Rujukan:** [kode ShortPostValidator](../src/editorial/short/validate.rs); [Operator O09](runbook/operator-runbook.md); [Recovery R11](runbook/recovery-playbook.md).

### Q050. Struktur Article yang lolos seperti apa?

`AR-SCHEMA` memerlukan plan khusus Article, 2–4 bagian, heading berbeda, dan 1–3 prose paragraphs per bagian. `AR-STRUCTURE` mengukur judul 5–12 kata/maksimal 100 karakter, satu lead, closing, urutan render, dan main text 300–700 kata.

Factual blocks masuk main-word count; judul, headings, dan references tidak. Tiap authored paragraph maksimal 120 kata. `AR-CHARSET`/`AR-EMOJI` tetap membatasi karakter dan maksimal satu emoji di body yang diizinkan, bukan judul/heading/fakta/sumber.

**Rujukan:** [kode ArticleValidator](../src/editorial/article/validate.rs); [Operator O12](runbook/operator-runbook.md).

### Q051. Article harus punya berapa fakta?

`AR-COVERAGE` untuk market memerlukan minimal tiga distinct factual blocks yang mencakup minimal dua pair, dengan setidaknya price atau quote-volume coverage. Itu batas bukti minimum, bukan izin menyimpulkan seluruh pasar atau menambahkan cerita penyebab harga.

Opportunity Article memerlukan summary, supply/unknown, dan human-verification/source-limit blocks. Summary menjaga free item, costs, serta deadline/unknown. Kalau bahan tidak cukup, lengkapi sumber terverifikasi; jangan mengisi panjang dengan klaim baru.

**Rujukan:** [kode ArticleValidator — coverage](../src/editorial/article/validate.rs); [Operator O12](runbook/operator-runbook.md).

### Q052. References Article dibuat model?

References dirakit deterministik dari evidence. `AR-REFERENCES` memeriksa source URLs, scope, timestamp, dan segment references yang tepat; authored text tidak boleh membuat source list atau link sendiri. `AR-PROVENANCE` memeriksa factual blocks terhadap ledger dan source map secara independen.

Tautan pada copy tidak otomatis dikunjungi aplikasi. Lo tetap membaca sumber saat review; references yang benar secara bytes belum membuktikan semua implikasi commentary benar.

**Rujukan:** [kode ArticleValidator — provenance dan references](../src/editorial/article/validate.rs); [Operator O12](runbook/operator-runbook.md).

### Q053. Article lebih panjang; boleh ada angka buatan di judul atau lead?

Tidak. `AR-NUMBERS` memindai authored title, lead, headings, prose, dan closing untuk digit maupun number words. Sesudah render, numeric spans harus punya source segment yang exact. Fakta tidak menjadi bebas dipindahkan ke judul hanya karena kuantitas itu ada di ledger.

`AR-VOICE` juga menjaga standalone “gue” di lead atau closing serta pola hype, forecast, advice, invented cause/experience. Angka nol di commentary bukan bukti commentary otomatis benar secara makna.

**Rujukan:** [kode ArticleValidator — authored fields dan unbound numbers](../src/editorial/article/validate.rs); [Research — Number budgets are about decisions, not digit counts](research/x-article-best-practices.md#number-budgets-are-about-decisions-not-digit-counts).

### Q054. Boleh mengulang paragraf supaya Article mencapai minimum?

`AR-REPETITION` menolak heading, factual block, dan prose paragraph berulang, termasuk variasi case/whitespace yang dinormalisasi. `AR-DUPLICATE` mengecek full-copy hash yang sudah delivered; membaginya jadi jumlah Telegram parts lain tidak membuat Article baru.

Parafrasa yang tetap terasa sebagai padding bisa lolos pengecekan string, jadi lo tetap menilai kegunaan setiap bagian. Jika bahan kurang untuk 300 kata yang berguna, reject atau tambah verified material, bukan mengakali rule pengulangan.

**Rujukan:** [kode ArticleValidator — repetition dan duplicate](../src/editorial/article/validate.rs); [Operator O12](runbook/operator-runbook.md).

### Q055. Seberapa fresh sumber harus tetap dijaga?

Untuk market short, batas umur close time adalah 15 menit saat generation, 30 menit sebelum delivery, dan 2 jam sebelum ready. Untuk market Article: 15 menit, 6 jam, lalu 24 jam. `SP-CURRENT`/`AR-CURRENT` memakai tahap yang sedang diperiksa.

Opportunity harus active version yang cocok, verified dalam 24 jam, supply bukan nol, serta deadline masih di depan jika diketahui; syarat ini diperiksa ulang. Waktu sumber/verifikasi juga tidak boleh lebih dari lima menit di masa depan. Window ready tidak memperpanjang job atau paket expired.

**Rujukan:** [Operator O06](runbook/operator-runbook.md); [kode ShortPostValidator](../src/editorial/short/validate.rs); [ArticleValidator](../src/editorial/article/validate.rs).

### Q056. Kalau semua rule lolos, kenapa masih wajib review manusia?

Validator membuktikan sifat yang bisa diperiksa deterministik: schema, ukuran, provenance, known phrases, dan freshness. Ia tidak membuktikan setiap parafrasa alami, bebas advice tersirat, atau tepat secara semantik. State automated `validated` tidak sama dengan human `ready`.

Checklist manusia menutup batas itu: dengarkan voice, cocokkan makna dengan sumber, cek hype/prediksi/advice yang lolos literal scan, lalu nilai timeliness. Reject atau edit jika ada masalah meski semua angka persis.

**Rujukan:** [NOTES Phase 4, Phase 6](../NOTES.md); [Operator O06, O12](runbook/operator-runbook.md); [ARCHITECTURE §8.4](ARCHITECTURE.md#84-phrase-policy-and-the-human-semantic-gate).

### Q057. Rentang 300–700 kata atau emoji ini terbukti bikin engagement X naik?

Repo tidak menetapkan bukti itu. Research note menyatakan riset performa X spesifik 2025–2026 belum terverifikasi pada penelusurannya. Batas 300–700 kata adalah acceptance rule aplikasi; usulan target 330–450 kata di research adalah pilihan evaluasi lokal, bukan optimum platform yang terukur.

Hal yang sama berlaku untuk jumlah kalimat dan manfaat emoji. Pakai rule implementasi untuk validitas, dan review manusia untuk relevance/voice; jangan mengubah usulan research menjadi janji engagement.

**Rujukan:** [Research — Research access and limits](research/x-article-best-practices.md#research-access-and-limits); [Research — Length sweet spots and what remains unknown](research/x-article-best-practices.md#length-sweet-spots-and-what-remains-unknown); [Research — Emoji discipline and observation versus hype](research/x-article-best-practices.md#emoji-discipline-and-observation-versus-hype).

## Telegram dan kepastian delivery

### Q058. Arti header Review yang ada di tiap pesan apa?

Bentuknya `Review <namespace> draft <id> revision <n> part <index>/<total>`. Namespace mengikat pesan ke konteks instalasi/review; draft dan revision menentukan teks yang dituju, sedangkan part menunjukkan urutan paket. Namespace 8 bytes ditampilkan sebagai 16 karakter hex, bukan password.

Cocokkan identitas itu di seluruh parts sebelum review. Implementasi Phase 6 memberi header juga pada copy short, berbeda dari desain awal. Header adalah metadata review yang harus dilepas ketika copy ke X.

**Rujukan:** [Operator O05](runbook/operator-runbook.md); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration); [kode `header`](../src/telegram/package.rs).

### Q059. Article pecah jadi banyak pesan; mana yang disalin?

Salin hanya body copy sesuai urutan, termasuk factual blocks dan references Article. Lepaskan header Review tiap copy part; jangan ikut menyalin review card atau checklist. Export text lokal memberi exact copy tanpa perlu memisahkan envelope sendiri.

Paket dibagi setelah full Article lolos validator. Tiap envelope dibatasi 3.500 UTF-16 units, 4.096 scalars, dan 16.384 bytes. Jumlah parts mengikuti teks aktual, jadi bukan selalu jumlah yang sama untuk setiap Article.

**Rujukan:** [README §5](../README.md); [Operator O05, O10](runbook/operator-runbook.md).

### Q060. Kalau Telegram down, draft validnya hilang?

Copy valid tetap tersimpan dan bisa dibaca dengan `show` atau export. Memperbaiki transport tidak perlu regenerate. Polling, sending, provider, dan storage punya kondisi masing-masing; send blocked tidak otomatis berarti local review/history tidak bisa diproses.

Approve tetap memerlukan complete delivery dan currentness. Kalau sumber menjadi stale selama outage, aplikasi tidak boleh memaksa kirim/approve paket itu sebagai current. Ikuti R09–R11 untuk membedakan rejection, polling failure, dan ambiguity.

**Rujukan:** [README §1, §6](../README.md); [Recovery R09–R11](runbook/recovery-playbook.md).

### Q061. Uncertain artinya pesan gagal terkirim?

Artinya aplikasi tidak punya acknowledgment yang cukup untuk memastikan hasilnya. Pesan bisa sudah diterima Telegram sebelum timeout, body terputus, atau proses mati sebelum hasil commit. Bahkan HTTP 200 belum cukup tanpa response lengkap yang cocok.

Part uncertain tidak otomatis diputar ulang, dan part berikutnya menunggu predecessor selesai. Lihat chat, lalu pilih `/found` jika exact message ada atau explicit resend jika lo memutuskan perlu kirim lagi. Unknown tidak boleh dilabeli failed atau sent berdasarkan dugaan.

**Rujukan:** [README §6](../README.md); [Recovery R03, R11](runbook/recovery-playbook.md); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration).

### Q062. Kalau pesan uncertain ternyata ada, harus reply apa?

Reply `/found <part-id>` ke exact bot message untuk part tersebut dari akun/chat yang authorized. Kode mencocokkan bot identity, saved payload/hash, namespace, dan target. Reply ke card sambil memakai ID copy part lain ditolak sebagai `PART_REPLY_MISMATCH`.

Acknowledgment ini mencatat delivery dan membuka jalan ke part berikutnya; ia bukan approve. Tidak ada CLI `delivery --found` atau jalur memasukkan message ID sembarang pada alur yang didokumentasikan.

**Rujukan:** [README §6](../README.md); [Recovery R11 — Pesan persisnya terlihat](runbook/recovery-playbook.md).

### Q063. Kalau perlu resend, pakai ID yang mana?

Gunakan part ID: `sq --request-id "<request-id-resend>" delivery <part-id> --resend`. Pilih part failed/uncertain yang memang memerlukan keputusan itu; confirmed parts dipertahankan. Jika terminal putus, ulangi request ID dan part ID yang sama.

Resend bisa membuat remote duplicate jika attempt lama ternyata sudah sampai. Deduplikasi command hanya mencegah keputusan lokal ganda, bukan menjamin Telegram exactly-once. Jangan menjalankan resend CLI dan Telegram sekaligus hanya karena respons lambat; prosedur lengkap ada di R11.

**Rujukan:** [README §6](../README.md); [Recovery R11 — Perlu kirim lagi](runbook/recovery-playbook.md).

### Q064. Bisa teman gue approve lewat chat lain atau grup?

Review Telegram hanya menerima configured private actor/chat dan pesan bot yang dikenali. Chat ID harus pribadi dan authorized user harus cocok. Pesan dari orang lain, grup, atau target yang salah tidak memperoleh efek approval.

Namespace sendiri bukan credential dan tidak menggantikan pemeriksaan pengirim. CLI adalah akses lokal pada instalasi, jadi perlindungan private state/files tetap penting; pembatasan Telegram bukan janji bahwa pemilik akses mesin tidak bisa mengoperasikan CLI.

**Rujukan:** [README §1](../README.md); [NOTES Phase 5, Phase 6](../NOTES.md); [Operator O05–O06](runbook/operator-runbook.md).

### Q065. Kenapa reply ke pesan lama ditolak?

Revision mungkin sudah berubah atau namespace pesan berasal dari state sebelum restore/pergantian identitas. Review checks mengikat aksi ke saved bot message, draft, dan current revision. Old reply tidak boleh approve replacement yang belum lo baca.

Buka `sq show <draft-id>`, cocokkan paket terbaru, lalu ulangi keputusan pada target yang benar. `VERSION_CONFLICT` berarti ambil revision current; `UNKNOWN_NAMESPACE_OR_REVISION_REPLY` berarti reply tidak cocok dengan konteks tersimpan. Restore mempunyai gate tambahan pada R18.

**Rujukan:** [README §8](../README.md); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration); [Recovery R18 dan register E05/E38](runbook/recovery-playbook.md).

### Q066. Gue sudah balas approve, tapi belum masuk. Apa harus edit pesan balasan tadi?

Cek lifecycle dan audit dahulu; receiver bisa sedang retry, blocked, atau target reply/revision salah. Edited user message tidak diproses sebagai command review baru. Kalau perlu keputusan ulang, kirim aksi eksplisit yang valid atau gunakan CLI dengan revision terbaru.

Outage panjang dapat melewati retention Telegram dan kehilangan aksi yang belum diterima. Sistem tidak menebak approval/rejection dari tidak adanya update. Mekanisme idle cursor setelah 24 jam membantu polling memakai cursor baru, tetapi tidak memulihkan pesan yang sudah hilang di layanan.

**Rujukan:** [Recovery R10](runbook/recovery-playbook.md); [ARCHITECTURE §13.2](ARCHITECTURE.md#132-incoming-updates-and-durable-acknowledgment); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration).

### Q067. Bot tidak bisa mulai karena PRIVATE_RECIPIENT_REQUIRED atau WEBHOOK_CONFLICT; gimana?

`PRIVATE_RECIPIENT_REQUIRED` meminta recipient private yang benar. Cocokkan ID dan authorized user, serta tekan Start pada bot. `WEBHOOK_CONFLICT` berarti bot masih dipakai webhook integrasi lain; lepas webhook melalui pengelola integrasi itu atau pakai bot khusus.

Aplikasi tidak menghapus webhook otomatis. Setelah konfigurasi privat diperbaiki, stop controller dengan rapi, restart satu instance, dan cek hasil setup/poll tersimpan. Ikuti R09/R10; jangan regenerate draft untuk memperbaiki konfigurasi Telegram.

**Rujukan:** [README §1, §8](../README.md); [Recovery R09–R10](runbook/recovery-playbook.md).

### Q068. Kalau bot atau tujuan chat diganti, kiriman lama langsung pindah?

Tidak dipindahkan diam-diam. Perubahan destination fingerprint membuat delivery lama `blocked_destination`. Setelah destination baru verified, command resend terkait menjadi permintaan eksplisit package baru ke tujuan itu; ini bisa mengirim seluruh paket dan memerlukan review baru.

Riwayat destination dan confirmed parts sebelumnya dipertahankan. Jadi jangan menganggap operasi ini hanya satu-part resend ke chat lama. Ikuti R09 untuk perubahan tujuan dan R11 untuk uncertainty biasa pada destination yang sama.

**Rujukan:** [Recovery R09, R11](runbook/recovery-playbook.md); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration).

## Gangguan dan recovery

### Q069. Saat ada masalah yang belum gue kenali, mulai dari mana?

Ikuti R01: antrekan `sq generation pause`, lalu jalankan `sq queue`, `sq doctor`, `sq metrics`, dan audit export ke nama file insiden baru. Jalankan satu per satu agar satu kegagalan tidak menutup jalur diagnostik berikutnya. Pending pause masih menunggu controller.

Bedakan intent dari hasil yang commit sebelum restart/retry/resend. Kalau disk atau database gagal, export bisa ikut gagal; catat pesan dan masuk cabang storage, bukan menganggap file audit pasti berhasil dibuat.

**Rujukan:** [Recovery R01 — Dalam keadaan darurat](runbook/recovery-playbook.md).

### Q070. Proses ke-kill saat model sedang menjawab; perlu draft ulang?

Startup reconciliation menandai intent tanpa hasil sebagai `outcome_unknown` dan tetap menghitung reservation. Kalau kandidat sudah tersimpan, controller melanjutkan parsing/validation dari bytes itu. Kalau belum, bounded retry dapat terjadi sesuai cooldown, cap, dan expiry, dengan attempt baru.

Pastikan storage sehat dan controller lama sudah mati, lalu hidupkan satu controller. Periksa queue/audit sebelum meminta replacement. Jangan mengubah partial response jadi draft sendiri; langkah penuh ada di R02.

**Rujukan:** [Recovery R02](runbook/recovery-playbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q071. Proses mati ketika menyimpan hasil atau commit; apa command mesti diulang?

Efek mungkin sudah commit walau terminal belum menerima acknowledgment. State, audit, counters, dan outbox diikat transaksi; baca durable result dulu. Untuk submit ulang CLI, gunakan request ID dan payload asli agar command lama diambil kembali.

Kalau storage fault terjadi sebelum hasil network tersimpan, intent tetap unknown/uncertain. Perbaiki storage sebelum memulai pekerjaan eksternal lagi. Jangan membuat job complete lewat SQL atau menghapus WAL untuk membersihkan gejala; ikuti R04.

**Rujukan:** [Recovery R04](runbook/recovery-playbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q072. Proses mati saat kirim Telegram; apa yang dilakukan sesudah restart?

Part `sending` yang belum punya hasil menjadi `uncertain`. Confirmed message IDs lama tetap disimpan, dan parts berikutnya menunggu. Pesan mungkin sudah terlihat di chat, sehingga restart tidak otomatis mengirim ulang seluruh Article.

Ikuti R03, lalu R11: cocokkan exact part di chat, beri positive acknowledgment dengan `/found`, atau pilih explicit resend. Hanya complete package dan evidence yang masih current yang dapat masuk review/approve.

**Rujukan:** [Recovery R03, R11](runbook/recovery-playbook.md).

### Q073. ALREADY_RUNNING padahal file run.lock terlihat tua; boleh dihapus?

Jangan hapus. `run.lock` memakai exclusive OS file lock, bukan stale PID file. File boleh tetap ada sesudah proses selesai; lock dilepas ketika pemilik handle/proses mati. Menghapus file saat masih dipegang bisa membuat pemilik baru memakai inode berbeda.

Identifikasi proses controller/maintenance yang benar menurut R05. Stop lewat terminal atau pengelola proses pemilik, tunggu selesai, baru jalankan operasi berikutnya. Gunakan satu controller per canonical state directory.

**Rujukan:** [README §8](../README.md); [Recovery R05](runbook/recovery-playbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q074. Provider down atau sering timeout, apa gue restart terus?

Biarkan persisted retry/backoff bekerja. Transient model failures memakai delay dasar 15 lalu 45 detik dengan jitter 0–20%, dibatasi server minimum, spacing, breaker, dan expiry. Tiga transient failures membuka breaker lima menit; failed probes dapat memperpanjangnya menjadi sepuluh lalu tiga puluh menit.

Restart loop bukan cara mempercepat due time. Review copy tersimpan yang masih valid sambil membaca service state/audit. Untuk job terminal, minta linked retry setelah sebabnya beres; langkah lengkap R06.

**Rujukan:** [Recovery R06](runbook/recovery-playbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q075. Quota habis beda dengan provider down bagaimana?

Provider daily quota tampak sebagai `daily_quota`, `blocked_until`, atau `DAILY_QUOTA_EXHAUSTED`/`DailyQuota`. Cap lokal bisa habis tanpa error quota server. Ordinary rate-limit 429 dapat bersifat transient dan tidak selalu berarti tunggu besok.

Ikuti R07 untuk memeriksa hari UTC dan reset provider. Jangan hapus counters atau mengulang draft sebagai probe; restart tidak mengembalikan jatah. Kalau job expired sebelum reset, minta fresh work setelah kedua budget tersedia.

**Rujukan:** [README §8](../README.md); [Recovery — Membedakan provider down, quota, dan auth; R07](runbook/recovery-playbook.md).

### Q076. Key ada tapi provider masih blocked; apa yang dicek?

Presence lokal tidak membuktikan server menerima key. R08 membedakan auth, free-tier ineligible, missing model, unsupported capability, substitution, dan unknown quota metadata. Environment yang sudah ada juga mengalahkan environment file, termasuk nilai kosong yang salah.

Betulkan akses privat/config tanpa mencetak nilainya, restart satu controller, lalu tunggu metadata sukses. Persistent provider blocker tidak otomatis hilang karena restart atau cooldown lima menit. Periksa queue dan hasil metadata, bukan cuma baris credentials configured.

**Rujukan:** [README §1, §8](../README.md); [Recovery R08](runbook/recovery-playbook.md).

### Q077. Disk penuh atau state read-only; aman lanjut review?

Actual storage fault menghentikan external dispatch karena intent/result tidak dapat dijamin tersimpan. Soft pressure berbeda: default DB+WAL 1 GiB, generation pause pada 80%, sementara operasi lain hanya boleh lanjut jika writes dan prasyaratnya tetap sukses.

Ikuti R15 untuk ruang, inode, permission, dan ownership melalui admin. Jangan menghapus audit/candidates/WAL/SHM sebagai pembersihan. Resume yang segera diikuti `storage_pressure` lagi berarti penyebab belum selesai.

**Rujukan:** [Recovery R15](runbook/recovery-playbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

### Q078. Database corrupt; init ulang atau langsung timpa backup?

Pertahankan database bersama WAL/SHM dan hentikan controller dengan rapi jika masih hidup. R12 menjelaskan pemeriksaan integrity serta preservasi insiden offline. Error umum `SCHEMA_UNSUPPORTED`/`STORAGE_FAILED` saja belum memastikan corruption sebagai penyebab.

Gunakan restore terverifikasi jika prasyaratnya cocok. Corruption berat dapat membuat restore berhenti saat inventory state insiden; belum ada force-restore yang didokumentasikan. Jika itu terjadi, serahkan state dan pasangan backup/receipt ke integrator, tanpa overwrite manual.

**Rujukan:** [Recovery R12, R16](runbook/recovery-playbook.md).

### Q079. Migration gagal atau binary tidak mengenali schema; gimana?

R13 meminta binary yang kompatibel dengan migration history dan storage yang sehat. Schema pada sumber yang diperiksa adalah versi 3; migrations punya checksum dan diterapkan berurutan. Unknown/newer schema bukan izin membuat database kosong.

Jangan mengubah `user_version`, checksum, atau migration SQL lama agar penolakan hilang. Restore saat ini meminta schema backup yang sama dengan versi migration binary; ia bukan alat arbitrary downgrade/upgrade. Integrator perlu mengelola kompatibilitas bila versinya berbeda.

**Rujukan:** [Recovery R13](runbook/recovery-playbook.md); [NOTES Phase 5, Phase 6](../NOTES.md).

### Q080. Checksum mismatch; bisa edit JSON receipt supaya cocok?

Jangan. Migration checksum memeriksa SQL bytes, sedangkan backup checksum memeriksa file snapshot terhadap receipt JSON pasangannya. Keduanya masalah berbeda meski bisa memakai code error umum yang sama.

R14 menjelaskan cara memilih pasangan asli dan membandingkan SHA-256 tanpa mengubahnya. Jika hash tidak cocok, snapshot itu belum memenuhi receipt. Pakai pasangan valid lain atau minta integrator memeriksa sebab mismatch; membuka file SQLite saja belum menggantikan verifikasi.

**Rujukan:** [Recovery R14](runbook/recovery-playbook.md).

### Q081. Restore backup yang benar alurnya bagaimana?

Ikuti R16 sepenuhnya: stop controller, tunggu lock bebas, pilih pasangan `.sqlite3` dan `.json` terverifikasi dengan binary/schema kompatibel, lalu `sq restore --file "state/backups/<nama-backup>.sqlite3"`. Restore memverifikasi backup dan menyimpan database/WAL/SHM lama sebagai incident files.

Success restore mengganti review namespace, menaikkan restore epoch, dan menjeda generation untuk reconciliation. Itu belum berarti operasi boleh langsung resumed. Jika ada `restore.pending` atau restore terputus, pertahankan file dan libatkan integrator sesuai R16.

**Rujukan:** [README §7](../README.md); [Recovery R16, R18](runbook/recovery-playbook.md).

### Q082. Jam sistem loncat dan clock_blocked; restart cukup?

Tidak membuktikan jam sudah benar. ClockWatch membandingkan wall time dengan monotonic elapsed; anomali lebih dari lima menit memasang blocker. Startup juga mendeteksi persisted tick terlalu jauh di masa depan. Currentness tidak boleh dipaksakan saat jam belum tepercaya.

Ikuti R17: admin membetulkan sinkronisasi host, lalu antrekan `sq generation resume` dan periksa hasil controller. Resume tidak menghapus provider/restore/storage blocker lain. Setelah waktu benar, jobs yang ternyata sudah lewat batas boleh menjadi expired.

**Rujukan:** [README §8](../README.md); [Recovery R17](runbook/recovery-playbook.md).

## Data, privasi, dan pemulihan history

### Q083. Database disimpan di mana?

Default di `state/sq-alpha.sqlite3`, relatif terhadap project directory. Dengan setup README, itu berada di `/home/hatch/workspace/x/state/sq-alpha.sqlite3`. `config/settings.json` memuat storage directory; kalau instalasi memakai path lain, diagnostik filesystem harus disesuaikan.

State memerlukan direktori privat 0700 dan file 0600, serta disk lokal durable. Jangan menaruh live DB di temporary filesystem, shared multi-host volume, NFS, atau folder cloud-sync yang dianggap pengganti backup aplikasi.

**Rujukan:** [Operator O01](runbook/operator-runbook.md); [NOTES Phase 5](../NOTES.md#phase-5-storage-scheduler-controller-recovery); [ARCHITECTURE §10.1](ARCHITECTURE.md#101-database-and-transaction-rules).

### Q084. History apa saja yang disimpan?

Evidence raw/normalized, ledger, jobs/attempts, received candidates, plan/copy revisions, failed/passing validation reports, human submissions, review decisions, inbox/outbox, schedule slots, audit, dan counters tersimpan di state. Failed output bukan sekadar hilang ketika repair lolos.

Tujuannya supaya lo bisa menelusuri sumber, prompt/model, kenapa kandidat gagal/lolos, revision mana dikirim, kepastian delivery, dan keputusan manusia. Sebagian data privat termasuk actor/chat atau raw updates, jadi audit export bukan bahan publik otomatis.

**Rujukan:** [NOTES Phase 4–Phase 6](../NOTES.md); [ARCHITECTURE §10.2, §10.4](ARCHITECTURE.md).

### Q085. Key gue disimpan ke database atau dimasukkan ke draft?

Kontrak memuat secrets dari explicit environment file atau environment operator; environment yang sudah ada lebih dulu menang. Secret values tidak boleh disimpan sebagai service state, dicetak, atau dimasukkan ke draft. Routine diagnostics memakai codes/redaction, bukan nilai key/token.

Jangan anggap database backup otomatis membackup akses itu. Setup privat dan file settings/input perlu dikelola terpisah oleh operator. Ini juga bukan janji enkripsi semua data lokal: permission privat tetap bagian penting perlindungan state.

**Rujukan:** [README §1, §7](../README.md); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration); [ARCHITECTURE §4, §10.2, §14.1](ARCHITECTURE.md).

### Q086. Provider melihat apa, dan apakah responsnya dijamin langsung dihapus?

Kontrak membatasi prompt pada publishable evidence serta editorial instructions yang bounded; API keys, chat IDs, operator labels, local paths, unrelated audit, dan review messages tidak menjadi materi prompt. HTTP autentikasi tetap memakai akses integrasi sebagaimana diperlukan provider.

Jangan mengklaim provider-side deletion atau stateless retention. Desain mencatat Coarena menyimpan prompt/respons; aplikasi tidak memberi jaminan penghapusan sisi layanan. Simpan data sensitif yang tidak perlu di luar bahan editorial.

**Rujukan:** [ARCHITECTURE §6.1–§6.2](ARCHITECTURE.md); [NOTES Phase 2–3](../NOTES.md).

### Q087. Apa beda routine log dan audit export?

Routine log JSON ke stderr memuat event, IDs, reason, timing, atau hash yang sudah ditinjau. Desain melarang full prompt/copy/raw update, secret, token URL, serta chat ID di routine log. Audit database menyimpan history privat yang lebih lengkap; `sq audit export --file state/audit.jsonl` membuat salinannya.

Audit yang commit lebih kuat daripada log “request started/sent”. Export bisa berisi teks dan actor data, jadi perlakukan privat. Log retention dikelola operator dan tidak sama dengan canonical audit retention.

**Rujukan:** [README §6](../README.md); [Operator O11](runbook/operator-runbook.md); [ARCHITECTURE §10.4, §14.1](ARCHITECTURE.md); [kode `init_json`](../src/observability.rs).

### Q088. Cara backup dan apa yang harus disimpan?

Jalankan `sq backup` saat storage sehat. Offline success mencetak `Backup verified`; saat controller hidup, tunggu `backup_result` sukses di audit, bukan hanya backup queued. Simpan pasangan snapshot `.sqlite3` dan receipt `.json` di durable storage yang lo kontrol.

Daily maintenance due 00:15 UTC/07:15 WIB, dengan satu catch-up dan satu retry. Retention menyimpan tujuh successful daily snapshots dan satu pre-migration snapshot; manual backups tidak otomatis dibatasi tujuh. Settings, environment file, dan original input bukan bagian database backup.

**Rujukan:** [README §7](../README.md); [Operator O14](runbook/operator-runbook.md); [Recovery R16](runbook/recovery-playbook.md).

### Q089. Kenapa sesudah restore generation resume ditolak terus?

Restore sengaja mempertahankan ketidakpastian tentang delivery/review sesudah waktu backup. CLI punya `sq generation reconcile` untuk menampilkan item dan menerima keputusan per item; jalankan saat controller berhenti karena command ini membuka state dengan lock offline. Pakai item ID yang dicetak command, bukan draft/job/part ID, dan selesaikan part sebelum package/delivery, lalu draft.

Pilih `--confirm-sent` atau `--confirm-unsent` sesuai yang benar-benar lo ketahui; `--requeue` hanya berlaku pada item package/draft yang lolos gate dan bisa mengirim duplikat. Periksa daftar item yang tersisa sebelum `sq generation resume`. Ada drift dokumen: Quick Reference sekarang mencantumkan command ini, sementara README §7, Operator O19, dan Recovery R18 masih menyatakan belum ada command penyelesaian. Pastikan binary yang dipakai berasal dari source terkini; jangan menghapus flags/rows manual atau menebak outcome yang hilang.

**Rujukan:** [README §7](../README.md); [Quick Reference command list](runbook/quick-reference.md); [Operator O19](runbook/operator-runbook.md); [Recovery R18](runbook/recovery-playbook.md); [kode `GenerationCommand::Reconcile`](../src/app/commands.rs); [kode `restore_items`/`resolve_restore`](../src/app/recovery.rs).

### Q090. Bisa hapus history lama atau pakai audit JSONL sebagai restore?

Belum ada purge-history command pada alur operator ini. Canonical candidates/revisions/audit tidak dipurge otomatis; aplikasi melindungi append-only history terhadap update/delete biasa. Jika storage tumbuh, rencanakan backup/export/archive bersama integrator, bukan menghapus rows untuk membebaskan cap.

Audit JSONL dan exported copy adalah salinan untuk inspeksi, bukan sumber rekonstruksi live state. Restore membutuhkan verified database snapshot beserta receipt. Ketahanan append-only juga bukan tamper-proof terhadap orang yang menguasai file database.

**Rujukan:** [Operator O11, O14](runbook/operator-runbook.md); [Recovery R15–R16](runbook/recovery-playbook.md); [ARCHITECTURE §10.4](ARCHITECTURE.md#104-audit-events-and-retention).

## Batas tindakan, peluang, jadwal, dan status

### Q091. Bisa auto-post setelah approve atau jadwal tertentu?

Aplikasi tidak punya X client, X credentials, publication worker, atau scheduled publication action. Jadwal hanya meminta draft. Approve mengubah state review menjadi ready; `shared` hanya menyimpan laporan tindakan publikasi yang lo lakukan sendiri.

Tidak ada pengecekan ke X untuk memastikan teks benar-benar terbit atau sama dengan stored copy. Kalau lo mengubahnya di X, aplikasi tidak otomatis mengetahui perubahan itu. Jangan membaca `shared_reported` sebagai receipt platform.

**Rujukan:** [README §5, §10](../README.md); [Operator O10, O15](runbook/operator-runbook.md); [ARCHITECTURE §1](ARCHITECTURE.md#1-purpose-and-binding-boundaries).

### Q092. Boleh minta target harga atau advice asal ada disclaimer?

Kontrak melarang price predictions, financial advice, hype, serta jaminan profit/eligibility. Menambahkan disclaimer tidak membuat instruksi beli/jual atau forecast di kalimat lain menjadi didukung evidence. Known phrases dicek otomatis, dan implikasi yang tidak tertangkap tetap tanggung jawab review manusia.

Pakai aplikasi untuk observasi terikat sumber dan batasnya. Ia juga tidak menjalankan trading, klaim, wallet connection, sign, atau mint; pembahasan peluang bukan izin tindakan finansial otomatis.

**Rujukan:** [README §4, §10](../README.md); [ARCHITECTURE §5.3, §8.4](ARCHITECTURE.md); [Operator O06, O12](runbook/operator-runbook.md).

### Q093. Airdrop/free mint baru masuk otomatis dari internet?

Lo memeriksa sumber resmi sendiri lalu menyimpan seluruh `inputs/opportunities.json`. Root memakai `schema_version: 1` dan array `opportunities`; tiap entry memuat identitas, project, jenis, apa yang gratis, costs, official/verification URL, verification time/operator, serta deadline/supply atau explicit null.

Aplikasi tidak browsing URL, menemukan proyek, mengecek kontrak, atau menghubungkan wallet. Gunakan tabel field O17 dan `opportunities check` sebelum import. Pernyataan verified adalah assertion manusia bersumber, bukan automated safety certification.

**Rujukan:** [README §4](../README.md); [Operator O17](runbook/operator-runbook.md); [ARCHITECTURE §5.3](ARCHITECTURE.md#53-verified-opportunity-file).

### Q094. Opportunities check sukses berarti import dan generate langsung jalan?

`sq opportunities check --file inputs/opportunities.json` hanya memvalidasi file, tidak mengubah active catalog dan tidak menghubungi URLs. `import` mengantrekan authoritative replacement; controller harus memprosesnya. Import tidak membuat draft otomatis.

ID yang hilang dari file dicabut; array kosong valid mencabut seluruh katalog. File invalid ditolak seluruhnya. Setelah import sukses, pilih ID aktif lewat `draft --lane opportunity --opportunity <id>`. Struktur valid belum menjamin entry eligible sekarang; O18 menjelaskan pemeriksaannya.

**Rujukan:** [README §4](../README.md); [Operator O17–O18](runbook/operator-runbook.md).

### Q095. Supply atau deadline unknown boleh ditebak biar tulisan lengkap?

Tetap unknown. Supply yang diketahui adalah announced total supply, bukan sisa supply; supply nol membuat entry ineligible. `null` bukan nol dan bukan unlimited. Deadline unknown juga bukan bukti peluang terbuka selamanya.

Untuk `gas_only`, pengguna tetap membayar gas; jangan ubah menjadi semua gratis. Jangan menambahkan alokasi, profit, eligibility, reward, atau langkah klaim yang tidak ada di verified evidence. Opportunity Article memakai blocks explicit unknown agar batas itu tetap terlihat.

**Rujukan:** [README §4, §10](../README.md); [Operator O12, O17–O18](runbook/operator-runbook.md).

### Q096. Opportunity masih pakai ID yang sama; kenapa draft lama jadi stale?

Active source version bisa berubah walau slug sama. Import update/revocation, verifikasi melewati 24 jam, deadline lewat, atau supply nol memengaruhi eligibility. Delivery dan ready memeriksa kembali bound version terhadap katalog aktif, bukan cuma mengecek ID ada.

Periksa ulang sumber, rekam timestamp verifikasi sebenarnya, check/import file yang benar, lalu buat draft dari versi current. Jangan hanya memajukan timestamp supaya terlihat fresh. Pesan yang sudah dispatched tidak bisa ditarik kembali; status correction dan audit menjaga jejaknya.

**Rujukan:** [Operator O17–O18](runbook/operator-runbook.md); [NOTES Phase 6](../NOTES.md#phase-6-telegram-integration); [ARCHITECTURE §5.3](ARCHITECTURE.md#53-verified-opportunity-file).

### Q097. Mau ubah jam draft; cukup edit settings JSON?

Jadwal existing disimpan di database. Gunakan `sq schedule list`, lalu `sq schedule set <id> ...` dengan definisi format/lane/jam/weekday lengkap, atau `sq schedule disable <id>`. Tidak ada `schedule enable`; aktifkan kembali lewat `set`.

Default short 09:00/17:00 WIB dan Article Sabtu 10:00 WIB. Offset jadwal yang diterima 420 menit. Edit meningkatkan version/activation dan tidak replay consumed slots; disable/set juga tidak membatalkan job yang sudah admitted. Lihat contoh lengkap O16.

**Rujukan:** [README §3](../README.md); [Operator O15–O16](runbook/operator-runbook.md).

### Q098. Pause sama run --once bedanya apa?

`generation pause` adalah command durable untuk menghentikan generation baru sambil review/delivery yang memenuhi syarat tetap diproses. Operasi yang sudah dispatched tidak ditarik kembali. `generation resume` perlu diproses controller dan tidak menghapus quota, restore reconciliation, atau storage pressure yang masih berlaku.

`run --once` adalah controller sekali jalan saat controller lain sudah berhenti. Ia mengerjakan yang segera executable, tidak membuat recurring slots atau menunggu future backoff. Mode ini dapat melakukan network work; pesan selesai mode once bukan janji seluruh antrean kosong.

**Rujukan:** [README §3](../README.md); [Operator O03, O19](runbook/operator-runbook.md).

### Q099. Metrics mana yang menunjukkan masalah sekarang, dan mana history?

CLI mencetak durable counters lalu lima gauges: pending jobs, blocked jobs, undecided drafts, uncertain parts, pending commands. Counter total uncertain tetap naik secara history sesudah reconciliation; gauge uncertain parts menunjukkan sisa sekarang. Model reservations total juga kumulatif, bukan usage hari UTC ini.

Gauge nol sendiri tidak membuktikan provider sehat atau manusia sudah approve. Baca queue/doctor/audit bersama, cocokkan outcome tepatnya, dan ikuti O13 untuk query harian opsional. Adanya read models tambahan di `observability.rs` tidak otomatis berarti ada command/dashboard baru.

**Rujukan:** [Operator O13 dan contoh metrics idle](runbook/operator-runbook.md); [kode `print_metrics`](../src/app/commands.rs); [kode read models observability](../src/observability.rs).

### Q100. Arti exit codes 0, 2, 3, 4 apa?

`0` berarti read sukses atau perubahan diterima antrean. `2` berarti input/config invalid; perbaiki input. `3` berarti operational failure/blocker, termasuk integrasi unverified pada doctor. `4` berarti revision/state conflict; ambil state terbaru dengan `show`.

Untuk command mutasi, exit 0 saat admission masih bisa diikuti rejection ketika controller memproses. Periksa hasil durable lewat replay request ID yang sama, audit, show, atau queue sesuai entitas. Exit code bukan pengganti bukti delivery atau human approval.

**Rujukan:** [README §6](../README.md); [Operator O01](runbook/operator-runbook.md); [kode `AppError::exit_code`](../src/domain/errors.rs).
