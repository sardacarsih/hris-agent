# Optimasi sinkronisasi Kanpus

Gunakan `HRIS_LIVE=NO` dan `HRIS_REPLACE_MONTH=NO` selama verifikasi. Aplikasi tidak membuat indeks pada database HRIS. Hasil di bawah berasal dari data sintetis pada komputer pengembangan. Koneksi staging Oracle belum tersedia.

## Hasil pengukuran lokal

Setiap skenario memakai satu pemanasan dan 20 pengukuran. Persentil menggunakan urutan ke-10 dan ke-19. Gunakan selisih antarbaris untuk menilai bagian yang diukur saja.

| Operasi | Baris hasil atau masukan | Eksekusi SQL | p50 ms | p95 ms |
|---|---:|---:|---:|---:|
| PostgreSQL 18, kueri harian lama | 86.400 | 1 | 18,302 | 19,995 |
| PostgreSQL, kueri harian penuh baru | 86.400 | 1 | 10,843 | 12,725 |
| PostgreSQL, 15 menit terakhir | 900 | 1 | 0,121 | 0,166 |
| MySQL 8.4, kirim ulang dengan DELETE dan INSERT per ID | 500 | 1.000 DML | 72,779 | 122,831 |
| MySQL, kirim ulang dengan upsert | 500 | 1 DML | 4,883 | 8,200 |

PostgreSQL memakai 259.200 absensi sintetis, satu per detik, dan indeks `(checktime, userid) INCLUDE (checktype)` yang sama untuk semua skenario. EXPLAIN ANALYZE mengukur eksekusi server. Kueri lama memakai `Incremental Sort`. Urutan kolom asli memakai `Index Only Scan` dan menyentuh 335 buffer untuk sehari atau 8 untuk jendela pukul 23.45 sampai tengah malam. Waktu transfer, pengurutan waktu kembar di Rust, pemeriksaan jumlah saat ada tambahan, dan rekonsiliasi terpisah dari pengukuran ini.

MySQL memakai tabel sementara InnoDB dan primary key `(ABSENID, TANGGAL, IDDATA)`. Setiap putaran mengirim ulang 500 rekap identik dalam satu transaksi melalui SQLx, termasuk commit. Upsert menerima 500 baris logis walaupun nilainya sudah sama. Pengukuran tidak mencakup koneksi, pemeriksaan metadata, Oracle, atau jaringan produksi.

Pada tabel uji terpisah dengan 12.000 rekap teks selama 12 bulan, EXPLAIN FORMAT=JSON memperkirakan 12.000 baris diperiksa untuk DELETE Desember dengan konversi tanggal. Daftar tanggal juga memindai 12.000 baris jika hanya tersedia primary key tersebut. Setelah indeks uji `(IDDATA,TANGGAL,ABSENID)` ditambahkan di klaster sementara, daftar tanggal memakai akses `range` dengan estimasi 1.000 baris. Konversi lama tetap memakai `ALL`. Estimasi ini belum menunjukkan durasi DELETE aktual.

## Cara kerja dan pemeriksaan per tahap

1. **Woowtime.** Pool SQLx per mode memakai maksimal dua koneksi. Pergantian URL mengganti pool. Kueri memakai rentang setengah terbuka dan membaca hasil melalui stream. Rust tetap menampung satu vektor untuk rekonsiliasi dan pemulihan. Tanpa penanda perubahan dari sumber, jendela harian dimulai pada waktu lokal dikurangi 15 menit, paling awal pukul 00.00. Batas atas adalah tengah malam berikutnya. Samakan zona waktu aplikasi dan database.
2. **Rekonsiliasi.** Fingerprint SHA-256 Kanpus memakai waktu, ID, dan mesin. Hanya kelompok dengan waktu sama yang diurutkan ulang. Saat ada baris baru, jumlah sehari dibandingkan dengan posisi lama ditambah baris baru. Selisih memicu pemeriksaan penuh sebelum impor. Siklus parsial tidak menggeser tenggat lima menit. Kunci lama yang hilang memblokir penulisan otomatis saat terdeteksi. Koreksi yang lebih lama dapat baru diketahui saat rekonsiliasi penuh. Jalankan mode bulanan untuk data hari sebelumnya.
3. **Oracle.** Pemeriksaan parsial memakai bind hingga 500 ID dan memeriksa kolom ID alternatif pada unit lain. Laporan lengkap melakukan pemeriksaan master penuh. Hanya nama kolom yang disimpan di cache. Mulai ulang aplikasi setelah perubahan skema. Validasi mempertahankan TRIM dan CAST sampai tipe kolom serta aturan nol di depan dipastikan.
4. **Impor.** ID dan waktu dibulatkan ke bawah hingga detik untuk deduplikasi dalam pekerjaan. Perangkat pertama menurut urutan sumber dipertahankan. Array binding memakai NOT EXISTS, maksimal 500 baris per pengiriman, dan satu commit. Pastikan OCI dan server mendukung perhitungan baris per operasi array DML. Kegagalan batch membatalkan impor. Kunci proses Windows berlaku di satu komputer. Hindari penulis serentak antarhost.
5. **Rekap.** [Templat Kanpus](../sql/office.sql) menyaring karyawan aktif sebelum kombinasi tanggal, membatasi absensi dengan rentang tanggal, lalu mengagregasikan absensi, libur, dan izin secara terpisah. Filter unit libur dan izin dipasang ketika kolom IDDATA ada. Rekap parsial hanya memuat ID terdampak dengan jam masuk. Setelah ada impor parsial, rekonsiliasi berikutnya menghitung rekap lengkap. Minggu dikecualikan. Rekap bulanan harus memuat satu baris per karyawan aktif per tanggal selain Minggu, termasuk karyawan tanpa absensi.
6. **Pemulihan.** SQLite mencatat pekerjaan dan cakupan ID sebelum batch Oracle. Setelah commit, tahap publikasi menyimpan ID yang sama. Jika proses berhenti saat hasil commit belum diketahui, pemulihan memakai NOT EXISTS. Posisi sukses baru diperbarui setelah publikasi atau konfirmasi operator. Pekerjaan versi lama tanpa daftar ID dipulihkan dengan cakupan lengkap.
7. **MySQL.** Aplikasi memeriksa InnoDB, tipe tanggal, kunci unik dan batas paket. Upsert harian digunakan hanya jika satu-satunya kunci unik mencakup tepat tiga kolom identitas tanpa prefix. Jalur lainnya menghapus sekumpulan ID pada tanggal dan unit yang sama sebelum insert. Bulanan mengganti seluruh periode KANPUS dalam satu transaksi. Untuk teks, aplikasi memvalidasi tanggal historis unik KANPUS sebelum memakai 28–31 parameter. Koreksi format yang tidak konsisten di staging lebih dahulu. Tipe DATE memakai rentang langsung. Identitas hasil bulanan dibaca kembali sebelum commit.

## Pengulangan tes

Dari root repositori di PowerShell, jalankan perintah berikut.

```powershell
pwsh -NoProfile -File .\build.ps1
pwsh -NoProfile -File .\tests\fixtures.ps1 -Benchmark
```

Untuk MySQL, gunakan `HRIS_TEST_MYSQL` pada skema khusus uji dengan izin tabel sementara. Tes transaksi membuat tabel sementara sendiri. Tes preflight memakai metadata tabel uji InnoDB yang sudah ada. Untuk Oracle, siapkan [skema kosong](../tests/oracle.sql) dan variabel staging sesuai [README](../README.md#tes-staging).

```powershell
$env:HRIS_TEST_BENCHMARK = '1'
cargo +stable-x86_64-pc-windows-msvc test --locked --release --features staging -- db::staging::mysql --ignored --nocapture
Remove-Item Env:HRIS_TEST_BENCHMARK
cargo +stable-x86_64-pc-windows-msvc test --locked --release --features staging -- db::staging::oracle_reports --ignored
```

Tes Oracle membandingkan seluruh 13 kolom dengan [acuan harian](../tests/baseline/daily.sql) dan [bulanan](../tests/baseline/monthly.sql), menguji konflik unit serta kegagalan batch kedua. Verifikasi juga pemulihan lintas sistem dengan memutus MySQL setelah commit Oracle di staging, memulai ulang aplikasi, dan memilih **Pulihkan**. Pastikan ID yang dikirim tepat sama, posisi sukses hanya maju sesudah pengiriman, dan pengulangan tidak menduplikasi absensi.

## Inventarisasi dan indeks kandidat

Jalankan skrip berikut secara terpisah pada staging yang mewakili volume sebenarnya. Periksa tipe, indeks yang sudah ada, estimasi dan hasil aktual sebelum memutuskan perubahan skema.

| Sistem | Pemeriksaan | Kandidat untuk dibandingkan |
|---|---|---|
| [PostgreSQL](../tools/explain/woowtime.sql) | ANALYZE menjalankan SELECT. Bandingkan baris, buffer, sort, waktu, serta biaya COUNT per bulan. | `checkinout(checktime)` atau `(checktime,userid)` pada PostgreSQL 9.3. Uji juga `INCLUDE(checktype)` mulai PostgreSQL 11. |
| [Oracle](../tools/explain/oracle.sql) | Periksa statistik tabel dan duplikasi. Gunakan SQL ID dan child cursor staging dengan akses V$SQL serta DBMS_XPLAN. Bandingkan A-Rows, E-Rows, Starts, Buffers dan ruang sementara. | Prioritaskan `HRD_FINGER(IDKARYAWAN,ABSENSI)`, lalu `HRD_KARYAWAN(IDDATA,NONAKTIF,ABSENID)`, `HRD_IZIN(NOABSEN,DARI)` dan `HRD_LIBURNASIONAL(IDDATA,TGLLIBUR)` jika IDDATA ada. |
| [MySQL](../tools/explain/mysql.sql) | Pilih contoh menurut tipe kolom. Gunakan EXPLAIN FORMAT=JSON untuk DML. Periksa juga biaya validasi DISTINCT tanggal historis. | `hrd_absensi(IDDATA,TANGGAL,ABSENID)` |

Jika statistik eksekusi Oracle belum dikumpulkan, uji SELECT di staging dengan hint `GATHER_PLAN_STATISTICS`. Skrip Oracle tidak menulis PLAN_TABLE. Tinjau biaya pemeriksaan duplikasi sebelum menjalankannya pada tabel besar. Pertimbangkan indeks ABSENID atau NOABSEN bersama IDDATA setelah memastikan jenis predikat cocok. Jangan membuat kunci unik sebelum memeriksa data historis dan aturan bisnis.

## Kolom HRD_FINGER.IDDATA

ID absen yang sama boleh dipakai di unit berbeda. Agar tapnya tidak tercampur, Agent menulis unit ke `HRD_FINGER.IDDATA`, dan rekap (`office.sql`, `fbn.sql`, `estate.sql`) hanya membaca tap dengan `IDDATA` unit itu atau `NULL`. Baris `NULL` adalah tap lama serta izin/cuti dari aplikasi HRD; baris itu tetap dihitung oleh setiap unit pemilik ID, seperti sebelumnya. Pemeriksaan duplikat sebelum insert juga per unit.

Agent mengisi `IDDATA` saat menulis tap ke Oracle, bukan dari mesin. Nilainya adalah unit job:
- Kanpus harian dan bulanan memakai `HRIS_OFFICE_SITE` dari `.env`, bawaannya `KANPUS`.
- Kebun memakai site yang dipilih di layar.
- Inbox memakai `KSKPKS`.

Tap ID bersama di mesin unit lain dicatat untuk karyawan unit job yang memiliki ID itu.

Mengganti `HRIS_OFFICE_SITE`:
1. Selesaikan semua pekerjaan tertunda Kanpus. Selama masih ada, Agent menolak berjalan dengan pesan "Selesaikan pekerjaan tertunda unit …".
2. Hentikan service.
3. Ubah `.env`.
4. Jalankan ulang service.

Unit selain `KANPUS` dianggap tujuan baru. Posisi rekonsiliasi dan progres antrean dimulai dari awal, dan tap yang sudah masuk untuk unit lama tidak dipindahkan.

Pasang kolom **sebelum** memasang Agent versi ini. Tanpa kolom, Agent berhenti dengan pesan "Kolom HRD_FINGER.IDDATA belum ada".

```powershell
sqlplus <pemilik>@//<host>:1521/<service> @tools/iddata/oracle.sql
```

Kolom boleh `NULL` tanpa default, jadi `ALTER TABLE` hanya mengubah metadata. Bagian 4 skrip menampilkan ID yang dipakai lebih dari satu unit; tap lama ID tersebut masih tercampur sampai DBA mengisi `IDDATA` barisnya. Rollback: hentikan Agent, pasang versi sebelumnya, lalu jalankan `tools/iddata/oracle_rollback.sql`.

## Indeks produksi

EXPLAIN pada produksi 16-12-2026 dengan akun Agent:
- **Oracle.** `HRD_FINGER` (469 ribu baris), `HRD_KARYAWAN` dan `HRD_IZIN` tidak memiliki indeks. Pemeriksaan `NOT EXISTS` sebelum insert memindai seluruh `HRD_FINGER` untuk setiap punch: sekitar 3.000 blok, 0,06 detik.
- **MySQL.** `hrd_absensi` (1,08 juta baris, `TANGGAL` teks) tidak memiliki indeks maupun kunci unik. SELECT pembanding dan DELETE harian memindai seluruh tabel, sekitar 2 detik per perintah. Pada REPEATABLE-READ, DELETE tanpa indeks juga mengunci baris semua unit sampai commit.

Skrip di `tools/index/` menambah satu indeks per database tanpa mengubah data. Masing-masing berisi pemeriksaan awal, pembuatan online dengan batas tunggu kunci 10 detik, dan verifikasi EXPLAIN. Jalankan setelah persetujuan DBA, di luar jam sibuk absensi, dengan pemilik tabel.

```powershell
sqlplus <pemilik>@//<host>:1521/<service> @tools/index/oracle.sql
mysql -h <host> -u <pengguna> -p <schema> < tools/index/mysql.sql
```

| Database | Indeks | Rollback |
|---|---|---|
| Oracle | `HRD_FINGER_IDK_ABS_IX (IDKARYAWAN, ABSENSI)`, `ONLINE` | `tools/index/oracle_rollback.sql` |
| MySQL | `idx_hrd_absensi_unit_tanggal_id (IDDATA, TANGGAL, ABSENID)`, `INPLACE`, `LOCK=NONE` | `tools/index/mysql_rollback.sql` |

Kedua indeks dipasang di produksi pada 16-12-2026 sekitar pukul 20.05 WIB. Hasil di bawah memakai akun Agent, ID contoh dengan 11 punch, dan tanggal 16-12-2026:

| Perintah Agent | Sebelum | Sesudah |
|---|---|---|
| Oracle: cek `NOT EXISTS` sebelum insert `HRD_FINGER` | Full scan, 2.987 blok, 0,06–0,09 dtk | Index range scan, 3 blok, < 0,01 dtk |
| Oracle: biaya plan `INSERT … NOT EXISTS` | 851 | 5 |
| Oracle: rekap harian `office.sql` untuk 1 ID | 3.417 blok, 0,04 dtk | 327 blok, 0,01 dtk |
| Oracle: validasi ID `HRD_KARYAWAN` | 121 blok | Tidak berubah (tanpa indeks, 902 baris) |
| Oracle: rekap bulanan KANPUS (4.023 baris) | Tidak diukur | Full scan `HRD_FINGER` tetap dipilih, 3.563 blok, 0,40 dtk |
| MySQL: SELECT pembanding 13 kolom | `ALL`, 1,08 juta baris, ~2,07 dtk | `ref`, 1 baris, 0,18 ms |
| MySQL: DELETE harian per ID | `ALL`, 1,07 juta baris | `range`, 1 baris |
| MySQL: DELETE rekap bulanan KANPUS | `ALL`, 1,07 juta baris | `range`, ~596 baris per tanggal |

Indeks MySQL sengaja tidak unik. Kunci unik atas tiga kolom identitas akan membuat Agent beralih ke upsert, tetapi dapat menggagalkan penulis lain ke `hrd_absensi`. Selain itu, saat pemeriksaan terdapat 50.817 kelompok duplikat (129.183 baris) di semua unit. Duplikat KANPUS ada sampai 30-11-2026. Publikasi harian untuk tanggal yang memiliki duplikat ditolak dengan pesan `Duplikasi rekap MySQL`, termasuk INSERT terlambat untuk tanggal tersebut. Bersihkan duplikat dan tinjau semua penulis sebelum mempertimbangkan kunci unik.

## Pemantauan

```powershell
.\tools\metrics.ps1 -StateDir .\dist\state | Format-Table -AutoSize
```

Skrip menggabungkan log aktif dan tiga rotasi berdasarkan mode, pekerjaan, status gagal, serta tahap. p50 dan p95 dalam milidetik. Read menghitung baris yang diterima aplikasi, termasuk metadata dan verifikasi. Written menghitung hasil insert Oracle sebelum commit dan rekap logis MySQL yang dikonfirmasi. Skipped mencakup baris lama serta deduplikasi. SQL menghitung SELECT dan pengiriman DML eksplisit ke tiga database, di luar kontrol transaksi, aktivitas internal driver, dan SQLite. Pisahkan pekerjaan gagal saat menilai hasil. Gunakan log commit dan posisi SQLite untuk memastikan keberhasilan akhir.
