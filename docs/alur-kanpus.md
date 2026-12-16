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
