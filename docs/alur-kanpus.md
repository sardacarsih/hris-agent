# Alur absensi Kanpus: dari mesin finger ke aplikasi mobile

Diagram ini menggambarkan jalur trigger (`HRIS_SYNC_MODE=trigger`). Rincian instalasi, pemulihan dan rollback ada di [outbox.md](outbox.md).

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

## Ringkasan tahap

1. **Mesin → Woowtime.** Vendor menulis baris ke `checkinout`. Jam absensi berasal dari jam mesin.
2. **Trigger → outbox.** Dalam transaksi vendor, `trg_hris_attendance` menyalin INSERT valid sebagai `PENDING`. UPDATE dan DELETE menjadi `FAILED/CORRECTION_REVIEW`. Trigger lalu memanggil `pg_notify` dengan payload kosong.
3. **Worker.** LISTEN membangunkan worker. Worker mengklaim maksimal 500 event dengan lease 120 detik. Antrean juga diperiksa setiap 30 detik, dan rekonsiliasi berjalan setiap 5 menit.
4. **Oracle.** ID dicek ke `HRD_KARYAWAN`. Punch dimasukkan ke `HRD_FINGER` hanya jika belum ada (presisi 1 detik). Rekap disusun dari `sql/office.sql`, lalu Oracle di-commit. Commit ini dicatat di SQLite.
5. **MySQL.** Rekap dibandingkan 13 kolom dengan `hrd_absensi`, lalu hanya baris yang berubah yang ditulis dengan `IDDATA='KANPUS'`. Setelah itu event outbox menjadi `DONE` dengan outcome `PUBLISHED`, `UNCHANGED`, `DUPLICATE` atau `EXCLUDED`.
6. **Mobile.** Backend Go membaca `hrd_absensi`, lalu aplikasi Flutter menampilkannya saat refresh. HRIS Agent tidak mengirim notifikasi ke perangkat.

Target dari tap sampai data terbaca di MySQL: p50 ≤ 2 detik, p95 ≤ 5 detik. Waktu sampai layar aplikasi diperbarui diukur terpisah.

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

- **Tipe kunci berbeda.** `HRD_FINGER.IDKARYAWAN` dan `HRD_IZIN.NOABSEN` bertipe NUMBER, sedangkan `HRD_KARYAWAN.ABSENID` bertipe VARCHAR2. Oracle mencocokkannya dengan `TO_NUMBER(ABSENID)`.
- **Kunci MySQL.** `hrd_absensi.ABSENID` berisi ABSENID dengan akhiran unit, misalnya `1000154-KANPUS`, bersama `IDDATA='KANPUS'` dan `TANGGAL` teks `DD-MM-YYYY`.
- **Woowtime ke Oracle.** `attendance_outbox.userid` dicocokkan ke `HRD_KARYAWAN.ABSENID` saat validasi. ID yang tidak cocok menjadi `FAILED/INVALID_OWNER`.
- **Libur per unit.** `HRD_LIBURNASIONAL` berlaku untuk semua karyawan dengan `IDDATA` yang sama, dicocokkan per tanggal.
- **Rekap.** Baris `hrd_absensi` dihitung dari `HRD_FINGER`, `HRD_IZIN` dan `HRD_LIBURNASIONAL` per karyawan per tanggal melalui `sql/office.sql`.
- **Pelacakan event.** `queue_progress` ada di `state/sync.sqlite` pada PC Agent. Tabel ini mengacu ke `attendance_outbox.event_id` dan `source.stream_id` di Woowtime.
