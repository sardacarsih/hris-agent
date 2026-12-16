# Kanpus real-time dari Woowtime ke MySQL

Mode ini menggunakan PostgreSQL 13 atau lebih baru, Oracle, MySQL InnoDB, serta SQLite lokal. Trigger merekam perubahan dan memanggil `pg_notify` dengan payload kosong. Worker Rust memproses antrean di luar transaksi Woowtime. Go dan Flutter tetap menggunakan kontrak yang sama. Waktu data tersedia di MySQL dan waktu layar diperbarui merupakan dua pengukuran terpisah.

## Instalasi DBA di staging

Gunakan skrip dari checkout yang sama dengan executable. ZIP aplikasi hanya berisi executable, README dan contoh konfigurasi. Jalankan dari root repositori dengan koneksi psql yang mengarah ke database uji. Gunakan konfigurasi layanan atau prompt kredensial psql. Periksa tujuan dengan `\conninfo` sebelum menjalankan migrasi.

1. Jalankan inventarisasi. Pastikan nama schema dan tabel, hak akses, versi, indeks, tipe, presisi, zona waktu, trigger lain dan cara vendor melakukan insert atau koreksi sesuai. Uji juga apakah impor vendor menonaktifkan trigger. TRUNCATE dan perubahan melalui sesi yang menonaktifkan trigger tidak mengirim event.
2. Gunakan role DBA terkontrol sebagai pemilik objek. Instalasi satu kali memakai transaksi, schema khusus dan batas tunggu lock lima detik. Instalasi berhenti bila schema sudah ada. Buat role login khusus Agent lebih dulu. Role penulis Woowtime tidak memerlukan akses tulis ke outbox.
3. Ganti `public`, `agent_reader` dan channel berikut sesuai lingkungan. Untuk schema lain, pastikan `checkinout` pada search_path login Agent mengarah ke tabel yang sama dengan trigger. Hindari schema yang dapat ditulis oleh pihak yang tidak dipercaya.
4. Gunakan koneksi langsung atau proxy dengan sesi tetap untuk LISTEN. Verifikasi memakai login Agent. Tidak ada perubahan pada tabel vendor selain pemasangan trigger.

```powershell
psql -X -v source_schema=public -f tools/outbox/inventory.sql
psql -X -v source_schema=public -v channel=hris_attendance -f tools/outbox/install.sql
psql -X -v source_schema=public -v agent_role=agent_reader -f tools/outbox/grants.sql
psql -X -U agent_reader -f tools/outbox/verify.sql
```

Kolom waktu disalin dari tipe asli `checktime`. Nilai timestamp tanpa zona diperlakukan sebagai WIB. Timestamptz menyimpan instan asli dan diolah sebagai WIB. ID dan jenis mesin memakai teks. Verifikasi mesin, server dan host Agent memakai jam yang sinkron. Lindungi outbox dan salinan cadangannya karena memuat catatan absensi. Trigger menggunakan hak pemilik fungsi dengan search_path terbatas. Pengguna Agent memiliki CRUD atas antrean untuk klaim, rekonsiliasi dan retensi.

**Risiko operasional** — penulisan outbox adalah bagian transaksi vendor. Kesalahan trigger, kapasitas disk habis atau antrean NOTIFY penuh dapat menggagalkan insert asal. Pantau ruang tabel, durasi commit dan `pg_notification_queue_usage()`. Uji kegagalan ini di lingkungan terisolasi dan siapkan skrip disable sebelum pemasangan.

## Pengoperasian

- Salin [.env.example](../.env.example). Pertahankan `HRIS_LIVE=NO` dan `HRIS_REPLACE_MONTH=NO` saat menjalankan **Tes sumber** dan **Periksa tujuan**. Gunakan `HRIS_SYNC_MODE=trigger` serta channel yang sama dengan instalasi. Tanpa kunci mode, Agent memakai polling setiap 1.000 ms. Mode polling dapat dipilih secara eksplisit.
- Setelah verifikasi dan persetujuan, matikan semua penulis lama untuk tujuan yang sama, termasuk VB.NET. Gunakan satu komputer penulis. Aktifkan `HRIS_LIVE=YES`, buka ulang Agent, pilih **Kanpus harian → Mulai otomatis** dan konfirmasi. Pertahankan aplikasi berjalan. Perubahan konfigurasi memerlukan restart.
- Pilih **Kanpus bulanan → Mulai otomatis** secara terpisah jika dibutuhkan. Isi kedua koneksi bulanan dan verifikasi tujuannya. Jadwal WIB berjalan sekali setelah pukul 22.00 pada hari aktif dan untuk bulan sebelumnya pada tanggal 1 setelah 00.15. Periode yang masih mempunyai event tertunda atau gagal menunggu peninjauan. SQLite mencatat jadwal sukses. Jika aplikasi melewatkan satu hari penuh, cocokkan periode yang terlewat sebelum melanjutkan.
- **Sinkron sekali**, impor manual dan pengiriman ulang manual tetap memakai jalur periode lama. Jangan gunakan pengiriman manual untuk mengatasi konflik ID tanpa meninjau datanya.
- Monitoring memperlihatkan kondisi LISTEN, hasil akses Oracle dan MySQL terakhir, antrean, event terbaru, commit terakhir, serta p50 dan p95 dari maksimal 1.000 sampel dalam sesi. Waktu finger berasal dari jam mesin. Data historis dapat menaikkan persentil. Umur antrean di atas lima detik, listener putus, atau angka gagal di atas nol memerlukan perhatian.

## Pemulihan

Sinyal hanya membangunkan worker. LISTEN diikuti pembacaan antrean saat startup dan setelah reconnect. Jendela penggabungan sinyal pertama maksimal 100 ms. Worker mengambil hingga 500 baris per klaim dan langsung mengambil batch berikutnya sampai habis. Klaim berlaku 120 detik, diperbarui setiap 30 detik. Pekerjaan lama yang belum selesai menghalangi penyalipan oleh event untuk ID dan hari yang sama.

Setiap kelompok tanggal memakai validasi lintas unit dan rekap Oracle sesuai tanggal asli. SQLite menyimpan stream, event, tujuan dan fase commit Oracle. Hasil commit yang belum pasti diperiksa ulang melalui insert idempoten. Setelah commit Oracle tercatat, retry hanya menyusun dan memublikasikan rekap. Worker membandingkan 13 kolom MySQL sebelum DML. Jika ACK PostgreSQL hilang, replay yang identik menghasilkan `UNCHANGED`. Transaksi independen ini menggunakan pengiriman yang dapat berulang. Jangan menghapus SQLite selama pemulihan.

- `PENDING` menunggu, `PROCESSING` sedang diklaim, `RETRY` dijadwalkan ulang setelah 1, 2, 5, 10 lalu 30 detik. Dengan `HRIS_AUTO_RETRY=NO`, kegagalan pemrosesan dialihkan ke `FAILED`.
- `DONE` menyimpan hasil `PUBLISHED`, `UNCHANGED`, `DUPLICATE` atau `EXCLUDED`. Setiap hari setelah 01.00 WIB worker menghapus hanya DONE lebih tua dari 30 hari secara default.
- `FAILED` mencakup ID tidak valid, konflik unit dan koreksi. UPDATE atau DELETE menyimpan nilai lama serta nilai baru jika ada. Periksa juga event INSERT untuk ID dan tanggal terkait. Tinjau dan cocokkan sumber, Oracle serta MySQL sebelum menandai koreksi sebagai DONE dengan outcome `REVIEWED` melalui tindakan DBA terkontrol untuk event terkait. Tidak ada penghapusan otomatis Oracle.
- Untuk INSERT gagal yang sudah dapat diproses dan sumbernya masih sah, jalankan `psql -X -v event_id=123 -f tools/outbox/retry.sql` setelah mengganti 123 dengan event yang diperiksa. Skrip hanya mengantrekan ulang INSERT berstatus FAILED.
- Setiap 30 detik worker memeriksa antrean cadangan. Rekonsiliasi setiap lima menit mencari catatan Woowtime hari ini dan kemarin yang belum terwakili dalam outbox. Ini dapat mengantrekan data yang sudah ada sebelum instalasi. INSERT terlambat yang tertangkap trigger tetap diproses untuk tanggal aslinya tanpa batas dua hari.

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

Fixture membuat cluster PostgreSQL lokal dengan akun Agent terpisah. Tes memeriksa transaksi rollback, penggabungan 500 event, antrean tertinggal 30 menit melalui simulasi umur event, reconnect, urutan retry, klaim kedaluwarsa, koreksi, retensi, disable dan rollback. Benchmark melakukan 1.000 INSERT setelah pemanasan untuk setiap skenario dengan commit terpisah per INSERT di cluster sementara. Waktu ini mencakup commit lokal dan perlu diuji lagi dengan transaksi vendor.

Untuk tes gabungan opsional, siapkan database lokal sekali pakai bernama `hris_outbox_fixture` di MySQL dengan tabel kosong sesuai [DDL fixture](../tests/outbox_mysql.sql). Isi `HRIS_FIXTURE_OUTBOX_MYSQL` dengan URL ke 127.0.0.1, lalu tambahkan `-OutboxMySql` pada perintah fixture. Tes menggunakan Oracle simulasi, PostgreSQL dan MySQL asli serta koneksi pembaca terpisah. Tes meninggalkan baris sintetis di database MySQL sekali pakai. Gunakan database bersih setiap kali mengulang tes.

Sebelum produksi, jalankan [tes staging Oracle dan MySQL](../README.md#tes-staging). Uji paling sedikit 1.000 absensi valid dengan mesin, Oracle dan MySQL staging yang sebenarnya, termasuk lonjakan 500 event. Bandingkan 13 kolom, jumlah, unit serta duplikasi. Ukur waktu dari tap sampai pembaca MySQL independen melihat hasil yang benar. Target p50 maksimal 2 detik dan p95 maksimal 5 detik. Periksa tambahan latensi INSERT p95 maksimal 10 ms termasuk transaksi vendor. Putuskan Oracle dan MySQL secara terpisah di staging dan uji restart sebelum serta sesudah ACK. Aktivasi produksi menunggu semua kriteria dan persetujuan instalasi. Pantau tujuh hari setelah aktivasi.

## Rollback

Hentikan monitoring dan pastikan transaksi aktif sudah selesai. Jika trigger mengganggu penerimaan mesin, prioritaskan disable segera. Pertahankan semua event dan catatan SQLite. Cocokkan pekerjaan yang tertunda sebelum mengaktifkan satu penulis dalam mode polling. Catat rentang waktu tanpa trigger untuk rekonsiliasi manual bila melewati dua hari.

```powershell
psql -X -v source_schema=public -f tools/outbox/disable.sql
```

Untuk mengaktifkan kembali trigger yang hanya dinonaktifkan, gunakan `enable.sql` lalu `verify.sql`. Untuk melepas trigger dan fungsi, gunakan `rollback.sql` sebagai DBA. Skrip mempertahankan schema beserta antrean. Jangan menjalankan ulang instalasi satu kali terhadap schema yang sudah ada. Pulihkan fungsi dan trigger dari migrasi yang ditinjau DBA bila diperlukan.
