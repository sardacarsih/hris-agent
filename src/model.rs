use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Local, Months, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Serialize, Deserialize)]
pub enum Mode {
    Daily,
    Monthly,
    Estate,
    Client,
    Inbox,
}
use Mode::*;
impl Mode {
    pub const ALL: [Self; 5] = [Daily, Monthly, Estate, Client, Inbox];
    pub fn label(self) -> &'static str {
        match self {
            Daily => "Kanpus harian",
            Monthly => "Kanpus bulanan",
            Estate => "Kebun",
            Client => "Kirim dari klien",
            Inbox => "Terima di server",
        }
    }
    pub fn route(self) -> &'static str {
        match self {
            Daily => "Woowtime  /  Oracle  /  MySQL",
            Monthly => "Woowtime  /  Oracle  /  MySQL",
            Estate => "Access  /  lognew.dat  /  Oracle  /  API",
            Client => "Access  /  lognewclient.dat  /  API",
            Inbox => "Berkas KSKPKS  /  Oracle  /  API",
        }
    }
    pub fn office(self) -> bool {
        matches!(self, Daily | Monthly)
    }
    pub fn interval(self) -> u64 {
        match self {
            Daily | Monthly => 10,
            Estate => 30,
            Client => 300,
            Inbox => 90,
        }
    }
}
pub const SITES: [&str; 6] = [
    "FBNPAHLAWAN",
    "KSKINTI",
    "KSKBBL",
    "KSKPKS",
    "FSLKEBUN",
    "FSKPKS",
];
/// A Kanpus unit code (HRIS_OFFICE_SITE): fits HRD_FINGER.IDDATA and is no estate or inbox unit.
pub fn office_site_ok(site: &str) -> bool {
    !site.is_empty()
        && site.len() <= 20
        && site
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !SITES.contains(&site)
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Plan {
    pub mode: Mode,
    pub site: String,
    pub start: NaiveDate,
    pub end: NaiveDate,
}
impl Plan {
    pub fn month(mode: Mode, site: &str, day: NaiveDate) -> Self {
        let first = day.with_day(1).unwrap();
        let last = first
            .checked_add_months(Months::new(1))
            .unwrap()
            .pred_opt()
            .unwrap();
        Self {
            mode,
            site: match mode {
                Inbox | Client => "KSKPKS",
                Daily | Monthly | Estate => site,
            }
            .into(),
            start: if mode == Daily { day } else { first },
            end: if mode == Daily { day } else { last },
        }
    }
    pub fn today(mode: Mode, site: &str) -> Self {
        Self::month(mode, site, Local::now().date_naive())
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.start <= self.end
                && self.start.year() == self.end.year()
                && self.start.month() == self.end.month(),
            "Tanggal harus berurutan dalam satu bulan."
        );
        ensure!(
            match self.mode {
                Daily | Monthly => office_site_ok(&self.site),
                Inbox | Client => self.site == "KSKPKS",
                Estate => SITES.contains(&self.site.as_str()),
            },
            "Unit tidak dikenal"
        );
        if self.mode.office() {
            ensure!(
                *self == Self::month(self.mode, &self.site, self.start),
                "Periode Kanpus tidak lengkap"
            );
        }
        Ok(())
    }
    pub fn dates(&self) -> (String, String) {
        (
            self.start.format("%d-%m-%Y").to_string(),
            self.end.format("%d-%m-%Y").to_string(),
        )
    }
    pub fn period(&self) -> String {
        self.start.format("%Y%m").to_string()
    }
    pub fn modern(&self) -> bool {
        matches!(self.site.as_str(), "FSKPKS" | "FBNPAHLAWAN")
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Punch {
    pub id: String,
    pub at: NaiveDateTime,
    pub device: String,
    pub code: String,
    pub name: String,
}
pub fn parse_time(text: &str) -> Result<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(text.trim(), "%d-%m-%Y %H:%M:%S"))
        .context("Format waktu tidak valid")
}
impl Punch {
    pub fn from_fields([id, stamp, device, code, name]: [String; 5]) -> Result<Self> {
        ensure!(!id.trim().is_empty(), "ID kosong");
        ensure!(
            [&id, &device, &code, &name]
                .iter()
                .all(|s| !s.contains(['\r', '\n', '\t'])),
            "Karakter pemisah di dalam kolom"
        );
        Ok(Self {
            id: id.trim().into(),
            at: parse_time(&stamp)?,
            device: device.trim().into(),
            code: code.trim().into(),
            name,
        })
    }
    pub fn line(&self) -> String {
        format!(
            "{:>8}\t{}\t{}\t{:>2}\t{}\r\n",
            self.id,
            self.at.format("%Y-%m-%d %H:%M:%S"),
            self.device,
            self.code,
            self.name
        )
    }
    pub fn display(&self) -> Vec<String> {
        vec![
            self.id.clone(),
            self.at.format("%d-%m-%Y %H:%M:%S").to_string(),
            self.device.clone(),
            self.code.clone(),
            self.name.clone(),
        ]
    }
}
pub fn read_log(text: &str, inbox: bool) -> Result<Vec<Punch>> {
    let mut result = vec![];
    for (n, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut f = line.splitn(5, '\t');
        let row: [String; 5] = std::array::from_fn(|_| f.next().unwrap_or_default().into());
        ensure!(
            line.matches('\t').count() >= 3,
            "Kolom kurang di baris {}",
            n + 1
        );
        if inbox && row[3].trim() == "0" {
            continue;
        }
        result.push(
            Punch::from_fields(row).with_context(|| format!("Log rusak di baris {}", n + 1))?,
        );
    }
    Ok(result)
}
pub fn save_log(path: &Path, rows: &[Punch]) -> Result<Vec<u8>> {
    ensure!(!rows.is_empty(), "Tidak ada catatan untuk diekspor");
    let data = rows
        .iter()
        .map(Punch::line)
        .collect::<String>()
        .into_bytes();
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(data)
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub absenid: String,
    pub nama: String,
    pub tanggal: String,
    pub nama_hari: String,
    pub nama_bulan: String,
    pub info_libur: String,
    pub info_libur2: String,
    pub jam_masuk: String,
    pub jam_terlambat: String,
    pub jam_istirahat: String,
    pub jam_kembali_istirahat: String,
    pub terlambat_istirahat: String,
    pub jam_pulang: String,
}
impl Summary {
    // Urutan kolom tabel desktop dan INSERT MySQL.
    pub fn fields(&self) -> [&str; 13] {
        [
            &self.absenid,
            &self.nama,
            &self.tanggal,
            &self.nama_hari,
            &self.nama_bulan,
            &self.info_libur,
            &self.info_libur2,
            &self.jam_masuk,
            &self.jam_terlambat,
            &self.jam_istirahat,
            &self.jam_kembali_istirahat,
            &self.terlambat_istirahat,
            &self.jam_pulang,
        ]
    }
}
pub fn payload(plan: &Plan, rows: &[Summary]) -> Value {
    let (start, end) = plan.dates();
    json!({"iddata":plan.site,"tglawal":start,"tglakhir":end,"data":rows})
}
pub fn in_scope(plan: &Plan, row: &Summary) -> Result<bool> {
    let date =
        NaiveDate::parse_from_str(&row.tanggal, "%d-%m-%Y").context("Tanggal rekap tidak valid")?;
    ensure!(
        row.absenid.ends_with(&format!("-{}", plan.site))
            && row.absenid.len() > plan.site.len() + 1,
        "Unit atau ID rekap tidak sesuai"
    );
    Ok(date >= plan.start
        && date <= plan.end
        && (plan.mode != Daily || !row.jam_masuk.trim().is_empty()))
}
