# HRIS Agent

[![Windows CI and Release](https://github.com/sardacarsih/hris-agent/actions/workflows/windows.yml/badge.svg?branch=main)](https://github.com/sardacarsih/hris-agent/actions/workflows/windows.yml)

**Sinkronisasi absensi untuk Windows x64** · Rust · PostgreSQL · Microsoft Access · Oracle · MySQL

HRIS Agent membantu operator kantor pusat dan kebun mengambil catatan mesin absensi, memeriksa rekap, dan mengirim hasilnya ke HRIS. Aplikasi desktop ini tampil dengan nama **HRIS Trigger** dan dijalankan melalui `hristrigger.exe`.

[Mulai cepat](#mulai-cepat) · [Alur data](#alur-data) · [Konfigurasi](#konfigurasi) · [Pemulihan](#pemulihan) · [Build](#build) · [Pengujian](#pengujian) · [Rilis Windows](#rilis-windows)

> [!IMPORTANT]
> Konfigurasi contoh menggunakan **Hanya baca**. Pertahankan `HRIS_LIVE=NO` sampai skema Oracle, transaksi MySQL, dan respons API terverifikasi di staging. Publikasi bulanan mengganti seluruh rekap **KANPUS** di MySQL untuk bulan yang diproses.

## Mulai cepat

### Coba tanpa koneksi

Unduh `hris-agent-<versi>-windows-x64.zip` dari [GitHub Releases](https://github.com/sardacarsih/hris-agent/releases) dan ekstrak seluruh isinya. Jika rilis belum tersedia, ikuti [langkah build](#build) untuk membuat paket Windows.

1. Tempatkan `hristrigger.exe`, `hris-access.exe`, dan [`.env.example`](.env.example) dalam satu folder. Gunakan folder yang hanya dapat ditulis oleh operator tepercaya.
2. Jalankan `hristrigger.exe`. Aplikasi membuka **Kanpus harian** tanpa memulai pemantauan.
3. Klik **Lihat contoh lokal**. Tabel akan menampilkan lima catatan fiktif. Coba cari nama atau ID karyawan.

### Hubungkan ke staging

Dari PowerShell di folder aplikasi, buat konfigurasi lokal tanpa menimpa berkas yang sudah ada.

```powershell
if (-not (Test-Path -LiteralPath .\.env)) {
    Copy-Item -LiteralPath .\.env.example -Destination .\.env
}
```

Isi [pengaturan untuk mode yang dipakai](#konfigurasi), lalu tutup dan buka kembali aplikasi. Periksa indikator **Hanya baca** sebelum melanjutkan.

| Tindakan | Yang diperiksa |
|---|---|
| **Tes sumber** | Koneksi Woowtime, jumlah catatan Access, atau ukuran berkas masuk |
| **Lainnya → Periksa tujuan** | Pemetaan unit Oracle dan konektivitas MySQL atau API sesuai mode |
| **Pratinjau** | Catatan mentah yang akan dibaca dari sumber |
| **Rekap** | Hasil yang sudah tersedia di Oracle untuk periode terpilih |

**Pratinjau** tidak menyimulasikan impor. Jika baris baru hanya terlihat di sumber, **Rekap** belum akan menampilkannya. Mode klien hanya mengunggah berkas sehingga tidak memiliki tombol **Rekap**.

## Alur data

```mermaid
flowchart LR
    PG[(Woowtime)] -->|Kanpus| ORA[(Oracle HRD)]
    MDB[(Access)] -->|Kebun| DAT[lognew.dat]
    DAT --> ORA
    MDB -->|Klien| FILE[lognewclient.dat]
    FILE --> UP[Layanan unggah]
    UP --> IN[Berkas masuk KSKPKS]
    IN -->|Server| ORA
    ORA -->|Rekap Kanpus| MY[(MySQL)]
    ORA -->|Rekap unit| API[API HRIS]
```

| Mode | Interval | Rentang sumber | Hasil |
|---|---:|---|---|
| Kanpus harian | Trigger atau polling 1 detik | Tanggal event atau hari ini saat polling | Rekap MySQL untuk ID terdampak |
| Kanpus bulanan | 22.00 WIB dan tanggal 1 pukul 00.15 WIB | Bulan berjalan dan bulan sebelumnya | Penggantian rekap bulanan KANPUS di MySQL |
| Kebun | 30 detik | Hari ini dan empat hari sebelumnya | Ekspor DAT, impor Oracle, lalu kirim rekap unit ke API |
| Kirim dari klien | 5 menit | Hari ini dan kemarin | Unggah `lognewclient.dat` melalui kolom multipart `file` |
| Terima di server | 90 detik | Isi berkas masuk KSKPKS | Abaikan kode verifikasi `0`, impor Oracle, lalu kirim rekap ke API |

Layanan unggah eksternal harus menyimpan berkas di lokasi yang dibaca mode **Terima di server**. HRIS Agent tidak menjalankan server HTTP.

Lihat [Proses absensi Kanpus](docs/alur-kanpus.md) untuk alur harian dan bulanan, aturan ID absen, layar status dan penanganan masalah.

Untuk **Kebun** dan **Terima di server**, nonaktifkan **Bulan ini** jika ingin memilih tanggal rekap dalam satu bulan. Gunakan format `DD-MM-YYYY`. Setiap mode menyimpan pilihan periode sendiri. Rentang pembacaan sumber tetap mengikuti tabel di atas.

## Konfigurasi

Simpan `.env` di samping `hristrigger.exe`. Nilai di berkas diutamakan. Aplikasi membaca variabel lingkungan proses untuk nama yang tidak tercantum di berkas. Gunakan kutip tunggal untuk jalur yang mengandung spasi dan *percent encoding* untuk karakter khusus pada nama pengguna atau kata sandi di URL database.

```dotenv
HRIS_LIVE=NO
HRIS_REPLACE_MONTH=NO
```

| Komponen | Variabel | Persyaratan |
|---|---|---|
| Kanpus harian | `HRIS_POSTGRES`, `HRIS_MYSQL` | PostgreSQL dengan tabel `checkinout` dan MySQL dengan tabel InnoDB `hrd_absensi` |
| Kanpus bulanan | `HRIS_POSTGRES_MONTHLY`, `HRIS_MYSQL_MONTHLY` | Pasangan koneksi tersendiri untuk proses bulanan |
| Oracle | `HRIS_ORACLE_DSN`, `HRIS_ORACLE_USER`, `HRIS_ORACLE_PASSWORD` | OCI 64-bit di `PATH` untuk semua mode kecuali klien |
| Access | `HRIS_MDB` | Driver ODBC Jet atau ACE 32-bit, tabel `CHECKINOUT` dan `USERINFO` |
| Berkas | `HRIS_LOG`, `HRIS_CLIENT_LOG`, `HRIS_INBOX` | Lokasi ekspor kebun, ekspor klien, dan berkas masuk server |

Siapkan dukungan OpenGL serta runtime Visual C++ x64 dan x86 di Windows. Samakan zona waktu komputer dan database. Jika Woowtime memerlukan tunnel, aktifkan sebelum menjalankan **Tes sumber**.

### Tujuan HTTP

| Unit atau fungsi | URL wajib | Kunci |
|---|---|---|
| FBNPAHLAWAN, FSKPKS | `HRIS_API_URL` | `HRIS_API_KEY` opsional |
| KSKINTI, KSKBBL, KSKPKS, FSLKEBUN | `HRIS_LEGACY_URL` | Kunci per unit atau `HRIS_LEGACY_KEY` |
| Unggahan klien | `HRIS_UPLOAD_URL` | `HRIS_UPLOAD_KEY` |

Gunakan HTTPS. HTTP hanya diizinkan untuk pengujian lokal di `127.0.0.1`. Kunci dikirim melalui header `X-API-Key`. Aplikasi mengutamakan kunci unit yang sesuai, yaitu `HRIS_KEY_KSKINTI`, `HRIS_KEY_KSKBBL`, `HRIS_KEY_KSKPKS`, atau `HRIS_KEY_FSLKEBUN`.

**Periksa tujuan** mengirim `HEAD`. Respons 405 atau 501 masih diterima karena beberapa layanan hanya mendukung `POST`. Uji pengiriman di staging untuk memastikan izin tulis.

Pengiriman memerlukan HTTP 2xx dan indikator keberhasilan yang dikenali. JSON seperti `{"status":true}` diterima. Respons seperti `{"error":"failed"}` ditolak meski HTTP 200. API lama dan unggahan juga menerima teks `ok`, `success`, `true`, atau `1`.

## Sinkronisasi

Setelah memeriksa koneksi staging, ubah `HRIS_LIVE=YES` dan buka ulang aplikasi. Pilih **Sinkron sekali** untuk membaca seluruh rentang sumber. Konfirmasikan mode, unit, dan periode sebelum melanjutkan.

- **Mulai otomatis** mengaktifkan mode yang dipilih. Aktifkan harian dan bulanan secara terpisah. **Hentikan** membiarkan pekerjaan aktif selesai dan membatalkan pemeriksaan berikutnya.
- **Kanpus harian** pada contoh baru memakai `HRIS_SYNC_MODE=trigger`. Gunakan executable dan skrip dari versi yang sama. Mulai `1.1.1-rc.1`, jalur ini diuji pada PostgreSQL 9.3.3 bawaan Woowtime dan 18.1. DBA memasang outbox terlebih dahulu di staging. Jalankan **Tes sumber** dalam mode baca untuk memeriksa pemasangan. Baca [panduan trigger, pemulihan dan rollback](docs/outbox.md).
- `HRIS_OFFICE_SITE` (bawaan `KANPUS`) menentukan kode unit Kanpus: `HRD_FINGER.IDDATA`, karyawan yang diperiksa, rekap Oracle dan `hrd_absensi.IDDATA`. Lihat [cara mengganti unit](docs/database.md#kolom-hrd_fingeriddata).
- Konfigurasi tanpa `HRIS_SYNC_MODE` memilih `polling`. Pemeriksaan harian membaca jendela 15 menit dan merekonsiliasi hari ini setiap lima menit. **Kebun** memeriksa isi saat jumlah berubah atau tiap lima menit. Klien dan server membaca isi sumber setiap siklus.
- **Kanpus bulanan** memeriksa jadwal per 30 detik ketika pemantauan bulanan aktif. Tanggal 1 mencakup periode bulan sebelumnya. Saat mode trigger aktif, selesaikan antrean dan koreksi periode terkait terlebih dahulu. Lihat [bagian Bulanan](docs/alur-kanpus.md#bulanan).
- **Impor ke Oracle saja** menyimpan catatan mentah. **Kirim rekap saja** menerbitkan hasil Oracle tanpa membaca ulang sumber. **Reset penghitung** menerima posisi sumber saat ini tanpa mengimpor data.

### Windows service (Kanpus)

Untuk komputer yang hanya menjalankan Kanpus, pasang sinkronisasi sebagai Windows service. Service berjalan tanpa login, langsung aktif setelah server menyala, dan menjalankan pemantauan harian serta jadwal bulanan sekaligus. Syaratnya `HRIS_LIVE=YES` dan `HRIS_MDB`, `HRIS_UPLOAD_URL`, `HRIS_INBOX`, `HRIS_API_URL`, `HRIS_LEGACY_URL` kosong. Service berjalan sebagai LocalSystem, jadi Oracle Instant Client 64-bit harus berada di samping `hristrigger.exe` atau di `PATH` sistem.

Jalankan sebagai Administrator, sesuaikan folder:

```powershell
sc.exe create HRISAgent binPath= "\"D:\HRISAgent\hristrigger.exe\" --service" start= delayed-auto DisplayName= "HRIS Agent Kanpus"
sc.exe description HRISAgent "Sinkronisasi absensi Woowtime ke Oracle HRD dan MySQL"
sc.exe failure HRISAgent reset= 86400 actions= restart/30000/restart/60000/restart/300000
sc.exe failureflag HRISAgent 1
sc.exe start HRISAgent
```

Jika worker berhenti karena error, service keluar dengan kode gagal dan Windows memulainya ulang sesuai `sc failure`. **Stop** menunggu batch aktif selesai. Alasan berhenti tercatat di `state\sync.log` dengan awalan `service:`.

Selama service aktif, buka `hristrigger.exe` untuk melihat layar **Sinkronisasi Kanpus**. Layar ini hanya membaca `state\status.json` yang ditulis service setiap detik. Isinya dijelaskan di [Layar status](docs/alur-kanpus.md#layar-status). Tombol **Mulai service** atau **Hentikan service** membutuhkan aplikasi yang dibuka sebagai Administrator. **Pulihkan** kiriman tertunda hanya aktif saat service berhenti. Jangan menjalankan **Mulai otomatis** dari aplikasi lama di komputer lain untuk tujuan yang sama.

Untuk melepas service:

```powershell
sc.exe stop HRISAgent
sc.exe delete HRISAgent
```

### Kinerja Kanpus

Dalam mode trigger, notifikasi PostgreSQL membangunkan worker Rust. Worker mengambil maksimal 500 event per klaim, dan hanya rekap yang berubah yang ditulis ke MySQL. Event berstatus `FAILED` ditinjau melalui panel **Perlu ditinjau**. Lihat [Proses absensi Kanpus](docs/alur-kanpus.md#harian).

Dalam mode polling, saat ada catatan baru di jendela harian, aplikasi memeriksa jumlah sumber dan membatasi rekap Oracle ke ID terdampak. Jika jumlah berbeda dari perkiraan, aplikasi membaca ulang seluruh hari. SQLite menyimpan cakupan ID untuk pemulihan. **Sinkron sekali** tetap membaca periode lengkap.

Oracle dan MySQL menerima maksimal 500 baris per batch. Penggantian bulanan di MySQL memerlukan daftar karyawan aktif dan tanggal lengkap selain Minggu. Aplikasi memeriksa hasil sebelum commit. Kolom `TANGGAL` dapat memakai tipe `DATE` atau teks konsisten `DD-MM-YYYY`.

Lihat [panduan optimasi database](docs/database.md) untuk inventarisasi indeks, EXPLAIN, hasil benchmark lokal, dan cara membaca p50 serta p95.

### Perlindungan data

Oracle harus menyediakan `HRD_KARYAWAN.IDDATA`. Kanpus dan FBNPAHLAWAN menggunakan `ABSENID`. Unit kebun lainnya menggunakan `NOABSEN`. Untuk unit kebun dan pemeriksaan manual, aplikasi menolak ID yang tidak terdaftar untuk unit aktif. ID yang sama boleh dipakai unit lain: `HRD_FINGER.IDDATA` memisahkan tap per unit (jalankan `tools/iddata/oracle.sql` sebelum memasang versi ini, lihat [docs/database.md](docs/database.md#kolom-hrd_fingeriddata)). Kanpus mengikuti [aturan ID absen](docs/alur-kanpus.md#aturan-id-absen): setiap ID harus milik tepat satu karyawan KANPUS. ID yang melanggar menjadi `FAILED` di harian dan dilewati di bulanan, tanpa menghentikan karyawan lain.

Impor Oracle melewati kombinasi ID dan waktu yang sudah ada dengan presisi satu detik. Penghapusan massal Oracle dinonaktifkan. **Biarkan `HRIS_REPLACE_MONTH=NO`** karena nilai `YES` memblokir impor bulanan. Pengaturan ini tidak membatalkan penggantian rekap bulanan di MySQL.

Pada mode polling, jika koreksi menghilangkan ID, waktu, atau mesin yang sebelumnya terdeteksi pada Kanpus atau pada hari pemantauan Kebun yang sama, aplikasi memblokir siklus otomatis. Hentikan pemantauan, cocokkan catatan lama di Oracle dengan sumber, lalu jalankan **Sinkron sekali**.

Gunakan satu komputer penulis per tujuan. Kunci Windows hanya mencegah dua proses HRIS Agent menulis bersamaan di komputer yang sama.

## Pemulihan

Untuk **trigger Kanpus**, gunakan status outbox dan [prosedur pemulihan event](docs/outbox.md). Tombol **Pulihkan** di bawah menangani pekerjaan manual, polling, dan mode lain yang memakai tabel SQLite `pending`.

Oracle melakukan commit sebelum publikasi MySQL atau API. Kegagalan publikasi dapat meninggalkan data yang sudah tersimpan di Oracle. Saat muncul **Tertunda**, buka mode dan unit yang ditunjukkan lalu periksa hasil di tujuan sebelum memilih tindakan.

| Kondisi | Tindakan |
|---|---|
| Seluruh kiriman sudah diterima | Pilih **Sudah diterima** untuk menyelesaikan pekerjaan tanpa mengirim ulang. |
| Kiriman belum diterima | Pilih **Pulihkan**. Aplikasi menyusun ulang rekap periode tersimpan atau mengunggah kembali isi berkas asli. |
| Status commit Oracle belum pasti | Gunakan **Pulihkan** untuk mengulang pemeriksaan duplikasi dan impor. **Sudah diterima** diblokir pada tahap ini. |
| Hanya sebagian data diterima atau hasilnya belum jelas | Cocokkan ID, tanggal, dan jumlah baris dengan tujuan. Tunda pengiriman ulang sampai dampak duplikasi diketahui. |

Pemulihan tetap tersedia setelah aplikasi ditutup. Identitas tujuan harus sama dengan saat pekerjaan dicatat. Kanpus harian dan bulanan berbagi antrean. Setelah pekerjaan selesai, aktifkan kembali pemantauan.

> [!WARNING]
> Lindungi `.env`, berkas absensi, dan folder `state` dengan izin Windows. Pekerjaan tertunda di `state/sync.sqlite` dapat memuat data pribadi tanpa enkripsi. Jangan menghapus folder ini saat ada pekerjaan tertunda atau menyertakannya dalam Git maupun paket distribusi.

Panel **Aktivitas** menampilkan kejadian terbaru. Berkas `state/sync.log` mencatat tahap, jumlah sukses, dan jumlah yang belum terkonfirmasi. Aplikasi menyimpan hingga tiga arsip log berukuran sekitar 1 MiB per berkas.

### Kendala umum

| Gejala | Pemeriksaan pertama |
|---|---|
| Access gagal atau melewati 60 detik | Periksa `hris-access.exe`, driver ODBC **32-bit**, jalur MDB, serta izin baca. |
| Oracle tidak dapat dibuka | Periksa OCI **64-bit**, `PATH`, DSN, dan hak akses skema. Batas panggilan 120 detik berlaku setelah terhubung. |
| MySQL menolak sinkronisasi | Pastikan `hrd_absensi` memakai InnoDB dan koneksi sesuai mode. Batas operasi PostgreSQL dan MySQL adalah 180 detik. |
| API merespons tetapi status gagal | Periksa URL, kunci unit, izin `POST`, dan isi respons. Pastikan kiriman belum diterima sebelum mencoba lagi. |

## Build

Gunakan PowerShell 7, Rust melalui `rustup`, dan Visual Studio Build Tools dengan dukungan C++ x64 serta x86. Jalankan dari folder yang berisi `Cargo.toml` dan `build.ps1`.

```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
rustup target add i686-pc-windows-msvc --toolchain stable-x86_64-pc-windows-msvc
pwsh -NoProfile -File .\build.ps1
.\dist\hristrigger.exe
```

Skrip menghasilkan aplikasi utama x64 dan pembaca Access x86 di `dist\`, beserta `.env.example` dan README. Distribusikan keempat berkas ini bersama-sama.

| Lokasi kode | Tanggung jawab |
|---|---|
| `src/realtime/`, `tools/outbox/` | Listener, klaim, pemulihan, jadwal Kanpus, dan migrasi PostgreSQL |
| `src/ui.rs`, `src/scheduler.rs` | Antarmuka, periode, dan jadwal pemantauan |
| `src/engine.rs`, `src/state.rs` | Urutan sinkronisasi, posisi SQLite, penguncian, dan pemulihan |
| `src/db.rs`, `src/db/`, `sql/` | Koneksi, transaksi, dan templat rekap Oracle. Kanpus harian dan bulanan berbagi `office.sql` |
| `src/model.rs`, `src/http.rs`, `src/config.rs` | Format DAT, model rekap, kontrak HTTP, dan konfigurasi |
| `access/` | Pembaca ODBC 32-bit yang dijalankan sebagai proses terpisah |

## Pengujian

### Tes lokal

```powershell
cargo +stable-x86_64-pc-windows-msvc test --locked --release
cargo +stable-x86_64-pc-windows-msvc clippy --locked --release --all-targets --all-features -- -D warnings
```

Untuk menyertakan tes integrasi Access dan PostgreSQL, jalankan build terlebih dahulu. Pastikan Jet 32-bit tersedia dan `initdb`, `pg_ctl`, serta `psql` ada di `PATH`.

```powershell
pwsh -NoProfile -File .\tests\fixtures.ps1
```

Skrip membuat MDB dan klaster PostgreSQL sementara, menggunakan HTTP lokal, lalu menghentikan PostgreSQL. Lokasi data uji dicetak pada akhir proses. Skrip opsional `tests/reports.ps1 -Legacy <folder-sumber-VB>` membandingkan acuan Kanpus di `tests/baseline/` serta templat Kebun dengan sumber lama. Tes Oracle di bawah membandingkan hasil acuan dengan `sql/office.sql`.

### Tes staging

Gunakan database uji terisolasi. Siapkan kedua koneksi berikut sebelum menjalankan rangkaian tes.

1. **Oracle** — siapkan skema kosong `HRIS_TRIGGER_TEST` dan jalankan `tests/oracle.sql` sekali di skema tersebut. Atur `HRIS_TEST_ORACLE_DSN` dan `HRIS_TEST_ORACLE_PASSWORD`. Tes memeriksa keempat laporan dan melakukan rollback atas data uji.
2. **MySQL** — atur `HRIS_TEST_MYSQL` ke URL skema uji yang mengizinkan pembuatan tabel sementara. Tes transaksi memeriksa rollback, pengulangan, dan pemisahan unit dengan tabel sementara InnoDB. Tes `mysql_preflight` juga memerlukan tabel uji InnoDB `hrd_absensi` dengan kolom `TANGGAL` untuk pemeriksaan metadata hanya baca.

```powershell
cargo +stable-x86_64-pc-windows-msvc test --locked --release --features staging -- db::staging:: --ignored
```

### Sebelum produksi

- [ ] Cocokkan ID, unit, jam, dan jumlah rekap dengan data acuan untuk hari kerja, Jumat, Sabtu, Minggu, izin, cuti, dan BA.
- [ ] Periksa keterlambatan kebun tepat pukul 07.01.00 dan jam pulang shift malam tepat pukul 08.00.00, termasuk saat berganti bulan.
- [ ] Uji pengiriman berulang, koneksi terputus setelah commit Oracle, pemulihan setelah restart, dan respons nyata setiap API.
- [ ] Siapkan cadangan dan hentikan penulis lama sebelum mengaktifkan HRIS Agent. Jika perlu beralih kembali, hentikan HRIS Agent dan periksa transaksi terakhir terlebih dahulu.

## Rilis Windows

[Windows CI and Release](https://github.com/sardacarsih/hris-agent/actions/workflows/windows.yml) berjalan untuk push ke `main`, pull request ke `main`, tag versi, dan pemicu manual **Run workflow**. Runner Windows memeriksa format dan Clippy, membangun kedua executable, lalu menjalankan tes lokal termasuk Access, PostgreSQL, dan HTTP. Tes Oracle dan MySQL staging memerlukan lingkungan terpisah.

Setelah tes lulus, unduh artefak `hris-agent-windows` dari halaman run selama 14 hari. Isinya berupa ZIP dan berkas checksum SHA-256. Untuk membuat paket yang sama secara lokal, jalankan `pwsh -NoProfile -File .\package.ps1 -Version v1.1.0` setelah build.

### Menerbitkan versi

Hanya push **tag versi baru** yang menerbitkan GitHub Release. Pilih commit yang sudah lulus CI dan sesuaikan nomor versi pada contoh berikut.

```powershell
git switch main
git pull --ff-only origin main
git tag -a v1.1.0 -m "HRIS Agent v1.1.0"
git push origin refs/tags/v1.1.0
```

Tag seperti `v1.1.0` atau `1.1.0` menghasilkan rilis stabil. Tag seperti `v1.2.0-rc.1` menghasilkan prarilis. Workflow memeriksa ulang commit dan checksum sebelum mengunggah ZIP serta berkas `.sha256`. Perbaikan untuk rilis yang sudah terbit menggunakan tag versi baru.

### Memeriksa unduhan

Unduh ZIP dan berkas `.sha256` dari rilis yang sama ke satu folder. Jalankan perintah berikut dengan nama ZIP yang sesuai sebelum mengekstrak paket.

```powershell
$zip = 'hris-agent-v1.1.0-windows-x64.zip'
$expected = (Get-Content -LiteralPath "$zip.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) {
    throw 'Checksum berbeda. Unduh ulang paket sebelum menjalankannya.'
}
Expand-Archive -LiteralPath $zip -DestinationPath .\hris-agent
```
