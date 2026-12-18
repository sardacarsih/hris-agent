# Kanpus real-time dari Woowtime ke MySQL

Mode ini menggunakan PostgreSQL, Oracle, MySQL InnoDB, serta SQLite lokal. Mulai `1.1.1-rc.1` jalur Woowtime diuji dengan PostgreSQL 9.3.3 dan 18.1. Trigger merekam perubahan dan memanggil `pg_notify` dengan payload kosong. Worker Rust memproses antrean di luar transaksi Woowtime. Go dan Flutter tetap menggunakan kontrak yang sama. Waktu data tersedia di MySQL dan waktu layar diperbarui merupakan dua pengukuran terpisah. Diagram alur, aturan ID absen dan layar status ada di [Proses absensi Kanpus](alur-kanpus.md).

## Kompatibilitas Woowtime

- Pakai psql 9.3 atau lebih baru. Gunakan paket aplikasi dan SQL dari versi yang sama. Eksekusi `verify.sql` juga memerlukan `sql/outbox_check.sql` dengan susunan direktori asli.
- Instalasi baru memakai `bigserial` dan memberi role Agent hak `USAGE` hanya pada sequence ID antrean. Identitas instalasi dan token klaim tidak memerlukan ekstensi PostgreSQL. Token klaim memakai 128 bit acak dari sistem operasi.
- Schema yang sudah dibuat oleh v1.1.0 di PostgreSQL modern tetap memakai identity. Pertahankan data, stream ID dan SQLite. Jangan instal ulang. Hentikan worker lama, verifikasi dengan login Agent, lalu jalankan satu versi worker.
- Pada PostgreSQL 9.3 dan 9.4, klaim memakai `FOR UPDATE` dan batas tunggu kunci tiga detik. Mulai 9.5, worker juga memakai `SKIP LOCKED`. Kedua jalur mengambil advisory lock dalam transaksi singkat yang berakhir sebelum komunikasi Oracle atau MySQL.
- PostgreSQL 9.3 adalah versi lama. Gunakan klaster pengujian terisolasi tanpa data pribadi. Jangan menjalankan migrasi langsung pada database absensi aktif. Persetujuan DBA dan pengujian transaksi vendor tetap diperlukan.

Referensi PostgreSQL 9.3 untuk [sintaks trigger](https://www.postgresql.org/docs/9.3/sql-createtrigger.html), [penguncian baris](https://www.postgresql.org/docs/9.3/sql-select.html) dan [perintah psql](https://www.postgresql.org/docs/9.3/app-psql.html).

## Instalasi DBA di staging

Gunakan skrip dari checkout yang sama dengan executable. ZIP aplikasi hanya berisi executable, README dan contoh konfigurasi. Jalankan dari root repositori dengan koneksi psql yang mengarah ke database uji. Gunakan konfigurasi layanan atau prompt kredensial psql. Periksa tujuan dengan `\conninfo` sebelum menjalankan migrasi.

1. Jalankan inventarisasi. Pastikan nama schema dan tabel, hak akses, versi, indeks, tipe, presisi, zona waktu, trigger lain dan cara vendor melakukan insert atau koreksi sesuai. Uji juga apakah impor vendor menonaktifkan trigger. TRUNCATE dan perubahan melalui sesi yang menonaktifkan trigger tidak mengirim event.
2. Gunakan role DBA terkontrol sebagai pemilik objek. Instalasi satu kali memakai transaksi, schema khusus dan batas tunggu lock lima detik. Instalasi berhenti bila schema sudah ada. Buat role login khusus Agent lebih dulu. Role penulis Woowtime tidak memerlukan akses tulis ke outbox.
3. Ganti `public`, `agent_reader` dan channel berikut sesuai lingkungan. Untuk schema lain, pastikan `checkinout` pada search_path login Agent mengarah ke tabel yang sama dengan trigger. Hindari schema yang dapat ditulis oleh pihak yang tidak dipercaya.
4. Gunakan koneksi langsung atau proxy dengan sesi tetap untuk LISTEN. Verifikasi memakai login Agent. Tidak ada perubahan pada tabel vendor selain pemasangan trigger.

```powershell
psql -X -v source_schema=public -f tools/outbox/inventory.sql
psql -X -v source_schema=public -o woowtime_triggers.sql -f tools/outbox/backup.sql
psql -X -v source_schema=public -v channel=hris_attendance -f tools/outbox/install.sql
psql -X -v source_schema=public -v agent_role=agent_reader -f tools/outbox/grants.sql
psql -X -U agent_reader -f tools/outbox/verify.sql
```

Kolom waktu disalin dari tipe asli `checktime`. Nilai timestamp tanpa zona diperlakukan sebagai WIB. Timestamptz menyimpan instan asli dan diolah sebagai WIB. ID dan jenis mesin memakai teks. Verifikasi mesin, server dan host Agent memakai jam yang sinkron. Lindungi outbox dan salinan cadangannya karena memuat catatan absensi. Trigger menggunakan hak pemilik fungsi dengan search_path terbatas. Pengguna Agent memiliki CRUD atas antrean untuk klaim, rekonsiliasi dan retensi.

**Risiko operasional** — penulisan outbox adalah bagian transaksi vendor. Kesalahan trigger, kapasitas disk habis atau antrean NOTIFY penuh dapat menggagalkan insert asal. Pantau ruang tabel, durasi commit serta umur event tertua. Pakai `pg_notification_queue_usage()` hanya jika fungsi tersedia pada server. Uji kegagalan ini di lingkungan terisolasi dan siapkan skrip disable sebelum pemasangan.

## Pengoperasian

- Salin [.env.example](../.env.example). Pertahankan `HRIS_LIVE=NO` dan `HRIS_REPLACE_MONTH=NO` saat menjalankan **Tes sumber** dan **Periksa tujuan**. Gunakan `HRIS_SYNC_MODE=trigger` serta channel yang sama dengan instalasi. Mode polling sudah dihapus; `HRIS_SYNC_MODE=polling` ditolak saat start.
- Setelah verifikasi dan persetujuan, matikan semua penulis lama untuk tujuan yang sama, termasuk VB.NET. Gunakan satu komputer penulis. Aktifkan `HRIS_LIVE=YES`, buka ulang Agent, pilih **Kanpus harian → Mulai otomatis** dan konfirmasi. Pertahankan aplikasi berjalan. Perubahan konfigurasi memerlukan restart.
- Di server khusus Kanpus, pasang Agent sebagai [Windows service](../README.md#windows-service-kanpus) agar harian dan bulanan berjalan tanpa login dan pulih otomatis setelah restart. Langkah GUI di bawah tetap berlaku untuk komputer tanpa service.
- Pilih **Kanpus bulanan → Mulai otomatis** secara terpisah jika dibutuhkan. Isi kedua koneksi bulanan dan verifikasi tujuannya. Periode yang masih mempunyai event tertunda, koreksi tap atau data tap tidak valid menunggu peninjauan; event gagal karena ID (`INVALID_OWNER`, `DUPLICATE_OWNER`) tidak menahan bulanan. Jika aplikasi melewatkan satu hari penuh, cocokkan periode yang terlewat sebelum melanjutkan. Jadwal, penggantian MySQL dan ID yang dilewati dijelaskan di [bagian Bulanan](alur-kanpus.md#bulanan).
- **Sinkron sekali**, impor manual dan pengiriman ulang manual tetap memakai jalur periode lama. Jangan gunakan pengiriman manual untuk mengatasi konflik ID tanpa meninjau datanya.
- Monitoring memperlihatkan kondisi LISTEN, hasil akses Oracle dan MySQL terakhir, antrean, event terbaru, commit terakhir, serta p50 dan p95 dari maksimal 1.000 sampel dalam sesi. Persentil diukur dari saat event siap diproses di Woowtime (`available_at`: event baru, jadwal retry atau antre ulang manual) sampai commit MySQL, sehingga event yang diantrekan ulang tidak membawa umur tap aslinya. Jeda mesin mengunggah tap ke Woowtime tidak termasuk. Umur antrean di atas lima detik, listener putus, atau angka gagal di atas nol memerlukan perhatian.

## Pemulihan

Sinyal hanya membangunkan worker. LISTEN diikuti pembacaan antrean saat startup dan setelah reconnect. Jendela penggabungan sinyal pertama maksimal 100 ms. Worker mengambil hingga 500 baris per klaim dan langsung mengambil batch berikutnya sampai habis. Klaim berlaku 120 detik, diperbarui setiap 30 detik. Pekerjaan lama yang belum selesai menghalangi penyalipan oleh event untuk ID dan hari yang sama.

Setiap kelompok tanggal memakai validasi lintas unit dan rekap Oracle sesuai tanggal asli. SQLite menyimpan stream, event, tujuan dan fase commit Oracle. Hasil commit yang belum pasti diperiksa ulang melalui insert idempoten. Setelah commit Oracle tercatat, retry hanya menyusun dan memublikasikan rekap. Worker membandingkan 13 kolom MySQL sebelum DML. Jika ACK PostgreSQL hilang, replay yang identik menghasilkan `UNCHANGED`. Transaksi independen ini menggunakan pengiriman yang dapat berulang. Jangan menghapus SQLite selama pemulihan.

- `PENDING` menunggu, `PROCESSING` sedang diklaim, `RETRY` dijadwalkan ulang setelah 1, 2, 5, 10 lalu 30 detik. Dengan `HRIS_AUTO_RETRY=NO`, kegagalan pemrosesan dialihkan ke `FAILED`.
- `DONE` menyimpan hasil `PUBLISHED`, `UNCHANGED`, `DUPLICATE`, `EXCLUDED` atau `IGNORED` (ID di `HRIS_IGNORE_IDS` yang bukan karyawan HRD). Event `FAILED` lama dengan `INVALID_OWNER` dari ID di daftar itu ditutup otomatis sebagai `REVIEWED`; `error_code` tetap disimpan. Setiap hari setelah 01.00 WIB worker menghapus hanya DONE lebih tua dari 30 hari secara default.
- `FAILED` mencakup ID yang tidak terdaftar untuk KANPUS (`INVALID_OWNER`), ID ganda di HRD (`DUPLICATE_OWNER`) dan koreksi. Event ini tampil per ID, dengan nama dari Woowtime, di panel **Perlu ditinjau** pada layar status. UPDATE atau DELETE menyimpan nilai lama serta nilai baru jika ada. Periksa juga event INSERT untuk ID dan tanggal terkait. Tinjau dan cocokkan sumber, Oracle serta MySQL sebelum menandai koreksi sebagai DONE dengan outcome `REVIEWED` melalui tindakan DBA terkontrol untuk event terkait. Tidak ada penghapusan otomatis Oracle.
- Untuk INSERT gagal yang sudah dapat diproses dan sumbernya masih sah, jalankan `psql -X -v event_id=123 -f tools/outbox/retry.sql` setelah mengganti 123 dengan event yang diperiksa. Skrip hanya mengantrekan ulang INSERT berstatus FAILED.
- Setiap 30 detik worker memeriksa antrean cadangan. Rekonsiliasi setiap lima menit mencari catatan Woowtime hari ini dan kemarin yang belum terwakili dalam outbox. Ini dapat mengantrekan data yang sudah ada sebelum instalasi. INSERT terlambat yang tertangkap trigger tetap diproses untuk tanggal aslinya tanpa batas dua hari.

Untuk menutup event yang sudah ditinjau, jalankan blok berikut dengan `psql -X -v ON_ERROR_STOP=1 -f`. Blok ini membatalkan seluruh perubahan bila jumlah barisnya tidak sama dengan hasil pemeriksaan, dan berjalan di PostgreSQL 9.3. Sebelum menjalankannya, ganti daftar ID, kode error, dan jumlah yang diharapkan (`3`). `error_code` tetap disimpan untuk audit.

```sql
BEGIN;
DO $$
DECLARE n int;
BEGIN
  UPDATE hris_agent.attendance_outbox
     SET status = 'DONE', outcome = 'REVIEWED', processed_at = now()
   WHERE status = 'FAILED' AND error_code = 'INVALID_OWNER'
     AND userid IN ('1000001', '1000002');
  GET DIAGNOSTICS n = ROW_COUNT;
  IF n <> 3 THEN
    RAISE EXCEPTION 'Diharapkan 3 event, ditemukan %', n;
  END IF;
END $$;
COMMIT;
```

Untuk `INVALID_OWNER` dan `DUPLICATE_OWNER`, menandai `REVIEWED` hanya merapikan panel, karena event ini tidak menahan bulanan. Untuk koreksi (`CORRECTION_REVIEW`), job bulanan berjalan pada pemeriksaan jadwal berikutnya setelah periode bulan itu bersih.

```sql
SELECT status, operation, error_code, outcome, count(*), min(created_at)
FROM hris_agent.attendance_outbox
GROUP BY status, operation, error_code, outcome;
```

## Pengujian dan penerimaan

```powershell
pwsh -NoProfile -File ./build.ps1
pwsh -NoProfile -File ./tests/fixtures.ps1 -Benchmark
```

Pastikan `initdb`, `pg_ctl` dan `psql` di PATH berasal dari versi PostgreSQL yang diuji. Fixture membuat klaster sementara khusus 127.0.0.1 dengan akun Agent terpisah. Pada 9.x, pengujian memakai autentikasi MD5 dengan kata sandi acak sementara dan kolom Woowtime (varchar, timestamp tanpa zona waktu, varchar). Untuk menguji bentuk kolom itu pada versi modern, tambahkan `-WoowtimeSchema`. Pengujian modern secara bawaan memakai integer dan timestamptz. Tes memeriksa transaksi rollback, penggabungan 500 event, antrean tertinggal 30 menit melalui simulasi umur event, reconnect, urutan retry, klaim kedaluwarsa, koreksi, retensi, disable dan rollback. Benchmark melakukan 1.000 INSERT setelah pemanasan untuk setiap skenario dengan commit terpisah per INSERT di cluster sementara. SQLx mengukur durasi satu perjalanan klien ke server hingga commit, dalam mikrodetik. Selisih p95 hanya berlaku untuk INSERT uji lokal. Latensi sampai MySQL perlu diukur terpisah.

### Hasil uji lokal 1.1.1-rc.1

Hasil satu putaran pada Windows dengan 1.000 INSERT sintetis per kondisi setelah 10 pemanasan. Klien SQLx dan server berada di komputer yang sama. Tidak ada transaksi Oracle atau MySQL dalam pengukuran ini.

| PostgreSQL | Bentuk sumber | p50 tanpa / dengan trigger | p95 tanpa / dengan trigger | Selisih p95 |
|---|---|---:|---:|---:|
| 9.3.3 | varchar, timestamp, varchar | 0,167 / 0,311 ms | 0,250 / 0,445 ms | 0,195 ms |
| 18.1 | integer, timestamptz, text | 0,105 / 0,183 ms | 0,173 / 0,287 ms | 0,114 ms |

Kedua putaran menjalankan 34 tes. Dalam uji persaingan, dua worker mencoba mengambil 500 event yang sama dan hanya satu yang mendapatkannya. Uji tambahan dengan schema serta channel kustom memverifikasi trigger INSERT, UPDATE dan DELETE pada instalasi 9.3.3 yang baru serta schema v1.1.0 pada 18.1.

Untuk tes gabungan opsional, siapkan database lokal sekali pakai bernama `hris_outbox_fixture` di MySQL dengan tabel kosong sesuai [DDL fixture](../tests/outbox_mysql.sql). Isi `HRIS_FIXTURE_OUTBOX_MYSQL` dengan URL ke 127.0.0.1, lalu tambahkan `-OutboxMySql` pada perintah fixture. Tes menggunakan Oracle simulasi, PostgreSQL dan MySQL asli serta koneksi pembaca terpisah. Tes meninggalkan baris sintetis di database MySQL sekali pakai. Gunakan database bersih setiap kali mengulang tes.

Sebelum produksi, jalankan [tes staging Oracle dan MySQL](../README.md#tes-staging). Uji paling sedikit 1.000 absensi valid dengan mesin, Oracle dan MySQL staging yang sebenarnya, termasuk lonjakan 500 event. Bandingkan 13 kolom, jumlah, unit serta duplikasi. Ukur waktu dari tap sampai pembaca MySQL independen melihat hasil yang benar. Target p50 maksimal 2 detik dan p95 maksimal 5 detik. Periksa tambahan latensi INSERT p95 maksimal 10 ms termasuk transaksi vendor. Putuskan Oracle dan MySQL secara terpisah di staging dan uji restart sebelum serta sesudah ACK. Aktivasi produksi menunggu semua kriteria dan persetujuan instalasi. Pantau tujuh hari setelah aktivasi.

## Persiapan PC produksi

Jalankan sebagai Administrator di PC Agent. Tutup HRIS Agent sebelum backup.

```powershell
pwsh -NoProfile -File tools/deploy/backup.ps1 -AgentDir D:\HRISAgent
pwsh -NoProfile -File tools/deploy/merge-env.ps1 -AgentDir D:\HRISAgent
```

`backup.ps1` menyalin seluruh folder Agent termasuk `.env` dan `state/sync.sqlite` ke folder bertanggal khusus Administrators dan SYSTEM, lalu memverifikasi SHA-256. `merge-env.ps1` hanya menerima `HRIS_POSTGRES`, `HRIS_ORACLE_DSN`, `HRIS_ORACLE_USER`, `HRIS_ORACLE_PASSWORD` dan `HRIS_MYSQL` dari `.env.pending`, tidak menampilkan nilainya, tidak mengubah `HRIS_LIVE`, dan menolak koneksi bulanan yang terisi.

## Rekonsiliasi awal

Ekspor hanya-baca untuk hari aktivasi dan sehari sebelumnya ke satu folder terlindungi. Simpan nilai kolom apa adanya tanpa pemangkasan spasi. Untuk ekspor Oracle lewat sqlplus, atur `NLS_LANG=AMERICAN_AMERICA.AL32UTF8` agar karakter seperti `’` pada nama tidak berubah.

| Berkas | Sumber |
|---|---|
| `woowtime.csv` | `psql -X -v day=2026-12-16 -o woowtime.csv -f tools/reconcile/woowtime.sql` |
| `karyawan.csv`, `finger.csv` | Dua SELECT di `tools/reconcile/oracle.sql` |
| `rekap.csv` | `sql/office.sql` dengan site `KANPUS` dan kedua tanggal |
| `mysql.csv` | `tools/reconcile/mysql.sql` |

```powershell
pwsh -NoProfile -File tools/reconcile/compare.ps1 -Dir D:\HRISAgent-recon
```

Skrip mencetak jumlah Woowtime per tanggal dan menulis `hasil.csv`. `SESUAI`, `BELUM_MASUK`, `REKAP_SESUAI` dan `REKAP_BELUM` dapat diproses rekonsiliasi worker. `KONFLIK_UNIT`, `TIDAK_TERDAFTAR`, `BUKAN_KANPUS`, `DUPLIKAT_ORACLE`, `HANYA_ORACLE`, `REKAP_BERBEDA`, `REKAP_DUPLIKAT` dan `HANYA_MYSQL` menghasilkan exit 1. Tunda aktivasi sampai setiap baris tersebut dijelaskan.

## Rollback

Hentikan monitoring dan pastikan transaksi aktif sudah selesai. Jika trigger mengganggu penerimaan mesin, prioritaskan disable segera. Pertahankan semua event dan catatan SQLite. Selama trigger nonaktif tetapi tabel outbox masih ada, rekonsiliasi Agent (`HRIS_RECONCILE_SECONDS`, bawaan 5 menit) tetap memasukkan tap hari ini dan kemarin ke antrean. Rollback penuh dengan `rollback.sql` menghentikan sinkronisasi Kanpus harian; setelah itu gunakan **Sinkron sekali** secara manual. Catat rentang waktu tanpa trigger untuk rekonsiliasi manual bila melewati dua hari.

```powershell
psql -X -v source_schema=public -f tools/outbox/disable.sql
```

Untuk mengaktifkan kembali trigger yang hanya dinonaktifkan, gunakan `enable.sql` lalu `verify.sql`. Untuk melepas trigger dan fungsi, gunakan `rollback.sql` sebagai DBA. Skrip mempertahankan schema beserta antrean. Jangan menjalankan ulang instalasi satu kali terhadap schema yang sudah ada. Pulihkan fungsi dan trigger dari migrasi yang ditinjau DBA bila diperlukan.
