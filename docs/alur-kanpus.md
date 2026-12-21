# Proses absensi Kanpus

Panduan ini menjelaskan cara HRIS Agent memproses absensi kantor pusat (unit `KANPUS`), dari tap di mesin finger sampai data terbaca oleh aplikasi mobile. Panduan ini ditujukan untuk operator, DBA dan HR.

- Pemasangan outbox, prosedur SQL pemulihan dan rollback ada di [outbox.md](outbox.md).
- Pemasangan Windows service ada di [README](../README.md#windows-service-kanpus).
- Indeks dan pengukuran kinerja ada di [database.md](database.md).

## Ringkasan

Kanpus memakai dua pekerjaan yang menulis ke tujuan yang sama:

| | Harian | Bulanan |
|---|---|---|
| Pemicu | Tap baru di Woowtime (trigger + `LISTEN`) | Jadwal 22.00 WIB setiap hari, ditambah 00.15 WIB pada tanggal 1 untuk bulan sebelumnya |
| Cakupan | ID dan tanggal pada event | Seluruh bulan kalender (tanggal 1 sampai akhir bulan) |
| Oracle `HRD_FINGER` | Insert jika belum ada | Insert jika belum ada |
| MySQL `hrd_absensi` | Hanya baris rekap yang berubah | Ganti rekap KANPUS bulan itu untuk semua hari selain Minggu |
| ID bermasalah | Event menjadi `FAILED`, tampil di **Perlu ditinjau**; event lain tetap diproses | Tap dilewati dan tampil di **Dilewati bulanan**; karyawan lain tetap diproses |

Di server Kanpus, kedua pekerjaan berjalan dalam satu Windows service `HRISAgent`. Layar **Sinkronisasi Kanpus** di `hristrigger.exe` hanya menampilkan status dari service tersebut.

Jaminan yang berlaku untuk keduanya:
- Oracle hanya menerima insert, tanpa penghapusan. Kombinasi ID dan waktu yang sudah ada dilewati dengan presisi satu detik.
- MySQL hanya disentuh untuk `IDDATA='KANPUS'`.
- Oracle selalu di-commit sebelum MySQL ditulis.

## Harian

Bagian ini menjelaskan jalur trigger (`HRIS_SYNC_MODE=trigger`).

```mermaid
flowchart TD
    A["Mesin finger<br/><small>Tap kartu atau sidik jari</small>"]
    B["Woowtime PostgreSQL<br/><small>INSERT ke checkinout</small>"]
    C["Trigger + outbox<br/><small>attendance_outbox, pg_notify</small>"]
    D["Worker HRIS Agent<br/><small>LISTEN, klaim maks. 500 event</small>"]
    E["Oracle HRD<br/><small>Cek ID, insert HRD_FINGER, commit</small>"]
    F["MySQL hrd_absensi<br/><small>Tulis rekap yang berubah, lalu ACK</small>"]

    X1["UPDATE / DELETE<br/><small>FAILED, tinjau manual</small>"]
    X2["Gangguan koneksi<br/><small>RETRY 1, 2, 5, 10, 30 dtk</small>"]
    S["SQLite lokal<br/><small>Checkpoint commit Oracle</small>"]

    subgraph luar["Di luar repo ini"]
        G["Backend Go<br/><small>Baca hrd_absensi KANPUS</small>"]
        H["Aplikasi Flutter<br/><small>Tampil saat refresh</small>"]
    end

    A --> B --> C --> D --> E --> F --> G --> H
    C --> X1
    D --> X2
    E --> S

    classDef agent fill:#EEEDFE,stroke:#534AB7,color:#3C3489
    classDef pengecualian fill:#FAECE7,stroke:#993C1D,color:#712B13
    classDef lain fill:#EFEFEF,stroke:#5E5E5E,color:#444444
    class C,D,E,F agent
    class X1,X2 pengecualian
    class A,B,S,G,H lain
    style luar fill:none,stroke:#878787,stroke-dasharray:4 4
```

Ungu: dikelola HRIS Agent. Koral: pengecualian. Abu-abu: sistem lain.

### Tahap

1. **Mesin ke Woowtime.** Vendor menulis baris ke `checkinout`. Jam absensi berasal dari jam mesin.
2. **Trigger ke outbox.** Dalam transaksi vendor, `trg_hris_attendance` menyalin INSERT yang valid ke `attendance_outbox` sebagai `PENDING`. UPDATE dan DELETE menjadi `FAILED/CORRECTION_REVIEW`. Trigger lalu memanggil `pg_notify` dengan payload kosong.
3. **Worker.** `LISTEN` membangunkan worker, yang lalu mengklaim maksimal 500 event dengan lease 120 detik. Antrean juga diperiksa setiap 30 detik, dan rekonsiliasi berjalan setiap 5 menit untuk menangkap tap hari ini dan kemarin yang belum masuk outbox.
4. **Oracle.** ID dicek dengan [aturan ID absen](#aturan-id-absen). Tap dimasukkan ke `HRD_FINGER` hanya jika belum ada. Rekap ID terdampak disusun dari `sql/office.sql`, lalu Oracle di-commit, dan commit itu dicatat di SQLite lokal.
5. **MySQL.** Rekap dibandingkan 13 kolom dengan `hrd_absensi`. Hanya baris yang berubah yang ditulis, lalu event menjadi `DONE`.
6. **Mobile.** Backend Go membaca `hrd_absensi`, lalu aplikasi Flutter menampilkannya saat refresh. HRIS Agent tidak mengirim notifikasi ke perangkat.

Target dari tap tercatat di Woowtime sampai data terbaca di MySQL: p50 ≤ 2 detik, p95 ≤ 5 detik.

### Status event

| Status | Arti |
|---|---|
| `PENDING` | Menunggu diproses |
| `PROCESSING` | Sedang diklaim worker |
| `RETRY` | Gangguan koneksi; dicoba lagi setelah 1, 2, 5, 10, lalu 30 detik |
| `DONE` | Selesai. Outcome: `PUBLISHED` (ditulis ke MySQL), `UNCHANGED` (rekap sama), `DUPLICATE` (ID dan waktu yang sama muncul dua kali dalam satu batch), `EXCLUDED` (tidak menghasilkan baris rekap, misalnya hari Minggu atau karyawan nonaktif), `IGNORED` (ID non-karyawan di `HRIS_IGNORE_IDS`) atau `REVIEWED` (ditutup DBA setelah ditinjau, atau otomatis untuk event `FAILED` lama dari ID di `HRIS_IGNORE_IDS`) |
| `FAILED` | Perlu ditinjau. Kode error: `INVALID_OWNER` (bukan karyawan KANPUS atau lintas unit), `DUPLICATE_OWNER` (ID dipakai lebih dari satu baris KANPUS), `CORRECTION_REVIEW` (koreksi atau hapus tap di Woowtime), `INVALID_ROW` (data tap tidak valid) |

Event `FAILED` tidak masuk Oracle. `CORRECTION_REVIEW` dan `INVALID_ROW` juga menahan job bulanan untuk periode yang sama sampai ditinjau DBA. `INVALID_OWNER` dan `DUPLICATE_OWNER` tidak menahan bulanan, karena job bulanan melewati tap ID tersebut sendiri. Event `DONE` dihapus otomatis setelah 30 hari.

## Bulanan

Job bulanan membangun ulang rekap satu bulan penuh dari Oracle. Fungsinya menangkap izin, cuti, libur dan koreksi HR yang dimasukkan langsung di Oracle, yang tidak terlihat oleh jalur harian.

```mermaid
flowchart TD
    J["Jadwal<br/><small>22.00 WIB, tanggal 1 juga 00.15 WIB</small>"]
    Q{"Periode bersih?<br/><small>tidak ada koreksi atau event belum selesai</small>"}
    W["Menunggu<br/><small>Bulanan menunggu verifikasi antrean</small>"]
    R["Baca Woowtime<br/><small>semua tap bulan itu</small>"]
    S["Lewati ID tidak valid<br/><small>log lewati_id_tidak_valid</small>"]
    V["Verifikasi ID yang punya tap"]
    O["Oracle HRD_FINGER<br/><small>insert jika belum ada, commit</small>"]
    P["Rekap office.sql<br/><small>karyawan aktif x tanggal</small>"]
    C{"Validasi roster<br/><small>semua karyawan aktif, semua hari kerja</small>"}
    M["MySQL hrd_absensi<br/><small>hapus dan isi ulang KANPUS selain Minggu, satu transaksi</small>"]
    F["Gagal<br/><small>alasan tampil di layar, coba lagi 30 dtk</small>"]

    J --> Q
    Q -- tidak --> W
    Q -- ya --> R --> S --> V --> O --> P --> C
    C -- lolos --> M
    C -- tidak --> F
    V -- error --> F

    classDef agent fill:#EEEDFE,stroke:#534AB7,color:#3C3489
    classDef pengecualian fill:#FAECE7,stroke:#993C1D,color:#712B13
    class R,S,V,O,P,M agent
    class W,F pengecualian
```

- **Jadwal.** `HRIS_MONTHLY_SCHEDULE` (default `22:00`) memproses bulan berjalan. Pada tanggal 1, `HRIS_PREVIOUS_MONTH_SCHEDULE` (default `00:15`) memproses bulan sebelumnya. Jam memakai WIB (+07:00). Pemeriksaan jadwal berjalan setiap 30 detik.
- **Koneksi.** Job memakai `HRIS_POSTGRES_MONTHLY` dan `HRIS_MYSQL_MONTHLY`. Kalau keduanya kosong, service hanya menjalankan harian.
- **Periode bersih.** Dalam mode trigger, job menunggu sampai tidak ada event outbox yang belum `DONE` untuk tanggal di bulan itu. Pengecualiannya event `FAILED` karena ID (`INVALID_OWNER`, `DUPLICATE_OWNER`): event ini tidak menahan bulanan. Koreksi tap (`CORRECTION_REVIEW`) dan data tap tidak valid (`INVALID_ROW`) tetap harus ditinjau dulu.
- **Penggantian MySQL.** Semua baris `IDDATA='KANPUS'` pada bulan itu, kecuali hari Minggu, dihapus dan diisi ulang dalam satu transaksi. Baris Minggu, misalnya "Libur Minggu" dari proses lain, tidak disentuh. Sebelum commit, hasilnya diperiksa: jumlah baris harus sama dengan karyawan aktif dikali hari kerja.
- **Sekali per hari.** Run yang sukses dicatat di `state/sync.sqlite`. Run yang gagal dicoba lagi setiap 30 detik sampai berhasil.
- `HRIS_REPLACE_MONTH` harus `NO`, karena nilai `YES` memblokir job bulanan.

Contoh pesan sukses di layar:

```text
Bulanan · 0 masuk Oracle · 4023 rekap dikirim · 202 tap dari 14 ID dilewati
```

## Aturan ID absen

**Setiap ID absen harus milik tepat satu baris `HRD_KARYAWAN` di unit KANPUS.** Kanpus memakai kolom `ABSENID`. Kolom `NOABSEN` milik unit lain ikut dihitung, karena unit kebun memakainya sebagai ID absen.

| Kondisi ID | Contoh | Harian | Bulanan |
|---|---|---|---|
| Tepat satu baris KANPUS | Karyawan biasa | Diproses | Diproses |
| Tidak ada di `HRD_KARYAWAN` | Kartu PJT, CS, visitor | `FAILED/INVALID_OWNER` | Tap dilewati |
| Hanya terdaftar di unit lain | `NOABSEN` karyawan kebun | `FAILED/INVALID_OWNER` | Tap dilewati |
| KANPUS dan unit lain sekaligus | ABSENID KANPUS = NOABSEN kebun | Diproses | Diproses |
| Dua baris KANPUS atau lebih | Karyawan tercatat ganda, atau dua orang memakai ID yang sama | `FAILED/DUPLICATE_OWNER` | Tap dilewati |

- Satu ID bermasalah tidak pernah membatalkan proses. Tapnya ditahan dan dicatat, sedangkan karyawan lain tetap diproses. Tap ID ganda tidak diproses, karena `office.sql` memasangkan tap yang sama ke setiap baris dengan ABSENID tersebut, sehingga bisa tercatat atas nama orang lain.
- Job bulanan hanya memeriksa ID yang punya tap pada bulan itu. Duplikat di data master untuk ID yang tidak tap tidak menghalangi apa pun.
- Karyawan yang tapnya dilewati tetap muncul di rekap sesuai roster `office.sql`, tetapi jam masuk dan pulangnya kosong selama tap itu belum ada di Oracle.
- **Perbaikan dilakukan HR di `HRD_KARYAWAN`**: daftarkan ID baru, pindahkan ID ganda ke satu baris, atau kosongkan `NOABSEN` karyawan nonaktif yang bentrok. Setelah itu, job bulanan berikutnya otomatis mengambil tap tersebut.
- ID yang sama di unit lain sah. Tap ditulis dengan `HRD_FINGER.IDDATA` = unit, dan rekap hanya menghitung tap unitnya sendiri ditambah baris lama tanpa `IDDATA`.
- Pemeriksaan seluruh karyawan unit tetap dipakai oleh **Periksa tujuan** dan **Rekap**. Kanpus harian hanya memeriksa ID yang punya tap.

## Layar status

Selama service berjalan, `hristrigger.exe` menampilkan **Sinkronisasi Kanpus**. Datanya dibaca dari `state/status.json`, yang ditulis service setiap detik. Data hanya ditampilkan kalau service berstatus Running dan berkas berumur paling lama 5 detik.

| Bagian | Isi |
|---|---|
| **Woowtime** | `LISTEN aktif` atau `LISTEN terputus`, jam event terakhir, serta latensi p50 dan p95 |
| **Oracle HRD**, **MySQL hrisdb** | Hasil akses terakhir: `Terhubung`, `Gagal` atau `Belum diuji` (setelah restart, sampai event pertama diproses) |
| **Antrean** | Jumlah `PENDING` + `PROCESSING` + `RETRY`, dan umur event tertua |
| **Gagal** | Jumlah event `FAILED` dan jumlah ID-nya |
| **Selesai hari ini** | Event `DONE` |
| **Bulanan berikutnya** | Jadwal run berikutnya, lalu hasil run terakhir (`Bulanan · …`) atau alasan gagalnya (`Bulanan gagal: …`, warna kuning) |
| **Perlu ditinjau** | Maksimal 20 ID dengan event `FAILED`: ID absen, nama di Woowtime, alasan, jumlah event, dan tap terakhir |
| **Dilewati bulanan** | ID yang tapnya dilewati run bulanan terakhir: ID absen, nama di Woowtime, alasan, jumlah tap, dan tap terakhir. Daftar ini kosong setelah service restart sampai run bulanan berikutnya; jumlahnya tetap tercatat di `state/sync.log` sebagai `lewati_id_tidak_valid` |
| **Terakhir diproses** | 50 karyawan terakhir yang masuk MySQL: jam, ID absen, nama (dari HRD, atau Woowtime bila tidak ada di HRD), mesin, lantai, jumlah tap, dan hasil |

Alasan di **Perlu ditinjau**: `INVALID_OWNER` tampil sebagai "Bukan karyawan HRD", `DUPLICATE_OWNER` sebagai "ID ganda di HRD", `CORRECTION_REVIEW` sebagai "Koreksi/hapus tap", dan `INVALID_ROW` sebagai "Data tap tidak valid".

Nama di Woowtime dibaca dari `userinfo`. Role Agent memerlukan `GRANT SELECT (userid, badgenumber, name, deptid, active) ON userinfo`. Tanpa grant itu, kolom nama tampil "—".

Mesin dan lantai dibaca dari nomor seri `checkinout.sn`, lalu `iclock.alias` dan `personnel_area.areaname` (lewat `iclock.areaid`). Role Agent memerlukan `GRANT SELECT (sn, alias, areaid) ON iclock` dan `GRANT SELECT (areaid, areaname) ON personnel_area`. Tanpa grant itu, kolom mesin berisi nomor seri dan kolom lantai tampil "-".

Latensi diukur dari saat event siap diproses di Woowtime (`available_at`) sampai commit MySQL. Jadi event yang diantrekan ulang tidak membawa umur tap aslinya. Jeda mesin mengunggah tap ke Woowtime tidak termasuk.

Alasan berhenti dan mulai service tercatat di `state/sync.log` dengan awalan `service:`. Setiap tahap job juga tercatat di sana, misalnya `oracle_commit` dan `lewati_id_tidak_valid`.

## Menangani masalah

| Gejala | Tindakan |
|---|---|
| **Perlu ditinjau**: "Bukan karyawan HRD" | Kartu non-karyawan boleh dibiarkan, karena tidak menahan bulanan. Agar tap berikutnya tidak muncul lagi, masukkan ID-nya ke `HRIS_IGNORE_IDS` di `.env` lalu restart service: event-nya ditutup `DONE` dengan outcome `IGNORED`, dan bulanan tidak lagi mencantumkannya di daftar ID dilewati. Jika ID itu kelak terdaftar di `HRD_KARYAWAN`, tapnya diproses normal. Event `FAILED` lama dengan alasan "Bukan karyawan HRD" dari ID itu ditandai `REVIEWED` otomatis oleh service dalam 30 detik setelah start. Untuk karyawan, HR mendaftarkan atau membetulkan ID-nya, lalu DBA mengantrekan ulang event INSERT-nya. Lihat [prosedur di outbox.md](outbox.md#pemulihan). |
| **Perlu ditinjau**: "ID ganda di HRD" | HR menyisakan satu baris `HRD_KARYAWAN` untuk ID itu: menghapus baris ganda, atau memberi ID baru ke orang lain. Setelah itu DBA mengantrekan ulang event INSERT-nya. Job bulanan berikutnya mengambil tapnya secara otomatis. |
| **Perlu ditinjau**: "Koreksi/hapus tap" | Cocokkan Woowtime, Oracle dan MySQL untuk ID dan tanggal itu, lalu DBA menandai `REVIEWED`. Oracle tidak pernah dihapus otomatis. |
| `Bulanan menunggu verifikasi antrean dan koreksi periode ini` | Masih ada koreksi tap, data tap tidak valid, atau event yang belum selesai di bulan itu. Tinjau "Koreksi/hapus tap" dan "Data tap tidak valid" di **Perlu ditinjau**. |
| `Bulanan gagal: …` | Baca pesannya. Kalau masalahnya koneksi, run akan pulih sendiri dalam 30 detik. Kalau masalahnya data master, teruskan ke HR. |
| `Antrean tertahan, periksa proses lain, koneksi atau pekerjaan tertunda` | Pengambilan antrean gagal. Peringatan ini hilang sendiri begitu pengambilan berikutnya berhasil. Kalau tetap muncul, periksa koneksi, proses Agent lain, atau pekerjaan **Tertunda**. |
| `LISTEN terputus` | Koneksi Woowtime putus. Worker menyambung ulang dan membaca antrean. Antrean cadangan tetap diperiksa setiap 30 detik. |
| **Tertunda** | Oracle sudah commit tetapi MySQL gagal. Hentikan service, lalu pilih **Pulihkan** (kirim ulang) atau **Sudah diterima**. Lihat [Pemulihan di README](../README.md#pemulihan). |
| Service berhenti sendiri setelah `.env` diubah | Ini disengaja ("Konfigurasi berubah"). Windows memulai ulang service sesuai `sc failure`. |

## Relasi tabel

Tabel tersebar di Woowtime (PostgreSQL), Oracle, MySQL dan SQLite lokal. Tidak ada foreign key fisik. Semua garis adalah relasi logis yang dicocokkan oleh trigger atau kode Agent.

```mermaid
erDiagram
    CHECKINOUT ||--o{ ATTENDANCE_OUTBOX : "trigger menyalin"
    SOURCE ||--o{ QUEUE_PROGRESS : "stream_id"
    ATTENDANCE_OUTBOX ||--o| QUEUE_PROGRESS : "event_id"
    HRD_KARYAWAN ||--o{ ATTENDANCE_OUTBOX : "ABSENID = userid"
    HRD_KARYAWAN ||--o{ HRD_FINGER : "ABSENID = IDKARYAWAN"
    HRD_KARYAWAN ||--o{ HRD_IZIN : "ABSENID = NOABSEN"
    HRD_KARYAWAN }o--o{ HRD_LIBURNASIONAL : "IDDATA"
    HRD_KARYAWAN ||--o{ HRD_ABSENSI : "ABSENID + -KANPUS"
    HRD_FINGER }o--o| HRD_ABSENSI : "rekap per tanggal"

    CHECKINOUT {
        varchar userid "Woowtime PG"
        timestamp checktime
        varchar checktype
    }
    SOURCE {
        uuid stream_id PK "Woowtime PG"
        regclass source_table
        text channel
    }
    ATTENDANCE_OUTBOX {
        bigint event_id PK "Woowtime PG"
        text operation
        text userid
        timestamp checktime
        date event_day
        text status
        text outcome
    }
    QUEUE_PROGRESS {
        text stream PK "SQLite lokal"
        int event_id PK
        text route
        int oracle_committed
    }
    HRD_KARYAWAN {
        varchar ABSENID "Oracle, kunci KANPUS"
        varchar NOABSEN
        varchar IDDATA "unit"
        nvarchar NONAKTIF
        varchar NAMA
    }
    HRD_FINGER {
        number IDKARYAWAN "Oracle, ditulis Agent"
        timestamp ABSENSI
        number IDMESIN
        varchar NO_IZIN
        varchar NO_CUTI
    }
    HRD_IZIN {
        number NOABSEN "Oracle"
        date DARI
        varchar IDDATA
        varchar KETERANGAN
    }
    HRD_LIBURNASIONAL {
        number IDLIBUR PK "Oracle"
        timestamp TGLLIBUR
        varchar IDDATA
        varchar INFOLIBUR
    }
    HRD_ABSENSI {
        varchar ABSENID "MySQL, id-KANPUS"
        varchar TANGGAL "DD-MM-YYYY"
        varchar IDDATA
        varchar JAMMASUK
        varchar JAMPULANG
        varchar INFOLIBUR
    }
```

Atribut yang ditampilkan hanya kolom yang dipakai Agent. `HRD_ABSENSI` menampilkan sebagian dari 13 kolom rekap.

- **Tipe kunci berbeda.** `HRD_FINGER.IDKARYAWAN` dan `HRD_IZIN.NOABSEN` bertipe NUMBER, sedangkan `HRD_KARYAWAN.ABSENID` bertipe VARCHAR2. `sql/office.sql` membandingkannya langsung (`E.ABSENID = A.IDKARYAWAN`), dan Oracle mengonversi tipenya secara implisit.
- **Kunci MySQL.** `hrd_absensi.ABSENID` berisi ABSENID dengan akhiran unit, misalnya `1000154-KANPUS`, bersama `IDDATA='KANPUS'` dan `TANGGAL` teks `DD-MM-YYYY`.
- **Woowtime ke Oracle.** `attendance_outbox.userid` dicocokkan ke `HRD_KARYAWAN.ABSENID` saat validasi. ID yang tidak memenuhi [aturan ID absen](#aturan-id-absen) menjadi `FAILED/INVALID_OWNER` atau `FAILED/DUPLICATE_OWNER` di harian, dan dilewati di bulanan.
- **Libur per unit.** `HRD_LIBURNASIONAL` berlaku untuk semua karyawan dengan `IDDATA` yang sama, dicocokkan per tanggal.
- **Rekap.** Baris `hrd_absensi` dihitung dari `HRD_FINGER`, `HRD_IZIN` dan `HRD_LIBURNASIONAL` per karyawan per tanggal melalui `sql/office.sql`.
- **Pelacakan event.** `queue_progress` ada di `state/sync.sqlite` pada PC Agent. Tabel ini mengacu ke `attendance_outbox.event_id` dan `source.stream_id` di Woowtime.
