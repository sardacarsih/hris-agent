use anyhow::{Context, Result};
use std::{collections::HashMap, env, path::PathBuf};

pub fn beside(name: &str) -> PathBuf {
    env::current_exe().expect("lokasi exe").with_file_name(name)
}
#[derive(Clone, PartialEq)]
pub struct Config(HashMap<String, String>);
impl Config {
    pub fn load() -> Result<Self> {
        let path = beside(".env");
        let mut fields = HashMap::new();
        if path.exists() {
            for item in dotenvy::from_path_iter(&path).context("Tidak dapat membuka .env")? {
                let (key, val) = item.map_err(|_| anyhow::anyhow!("Format .env salah"))?;
                fields.insert(key, val);
            }
        }
        Ok(Self(fields))
    }
    pub fn get(&self, key: &str, default: &str) -> String {
        self.0
            .get(key)
            .cloned()
            .or_else(|| env::var(key).ok())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default.into())
    }
    pub fn need(&self, key: &str) -> Result<String> {
        let v = self.get(key, "");
        anyhow::ensure!(!v.trim().is_empty(), "Isi {key} di .env");
        Ok(v)
    }
    pub fn database(&self, key: &str, mode: crate::model::Mode) -> Result<String> {
        if mode == crate::model::Mode::Monthly {
            self.need(&format!("{key}_MONTHLY"))
        } else {
            self.need(key)
        }
    }
    #[cfg(test)]
    pub fn fixture(items: &[(&str, &str)]) -> Self {
        Self(items.iter().map(|&(k, v)| (k.into(), v.into())).collect())
    }
    pub fn live(&self) -> bool {
        self.get("HRIS_LIVE", "") == "YES"
    }
    /// Only the Kanpus sync is configured; the UI then shows the service status screen.
    pub fn kanpus_only(&self) -> bool {
        [
            "HRIS_MDB",
            "HRIS_UPLOAD_URL",
            "HRIS_INBOX",
            "HRIS_API_URL",
            "HRIS_LEGACY_URL",
        ]
        .iter()
        .all(|k| self.get(k, "").trim().is_empty())
    }
    /// Both monthly connections are set; otherwise the service runs only the daily sync.
    pub fn monthly_configured(&self) -> bool {
        ["HRIS_POSTGRES_MONTHLY", "HRIS_MYSQL_MONTHLY"]
            .iter()
            .all(|k| !self.get(k, "").trim().is_empty())
    }
    /// Unit of the Kanpus jobs: HRD_FINGER.IDDATA, HRD_KARYAWAN scope and MySQL IDDATA.
    pub fn office_site(&self) -> Result<String> {
        let site = self.get("HRIS_OFFICE_SITE", "KANPUS").trim().to_uppercase();
        anyhow::ensure!(
            crate::model::office_site_ok(&site),
            "HRIS_OFFICE_SITE tidak valid: {site}"
        );
        Ok(site)
    }
    pub fn replace(&self) -> bool {
        self.get("HRIS_REPLACE_MONTH", "") == "YES"
    }
    pub fn state_dir(&self) -> PathBuf {
        #[cfg(test)]
        if let Some(dir) = self.0.get("TEST_STATE") {
            return PathBuf::from(dir);
        }
        beside("state")
    }
    pub fn log(&self, mode: crate::model::Mode) -> PathBuf {
        use crate::model::Mode::*;
        match mode {
            Client => self.get("HRIS_CLIENT_LOG", r"D:\Komar\att\lognewclient.dat"),
            Inbox => self.get(
                "HRIS_INBOX",
                r"D:\Komar\hristrigger\uploads\lognewclientkskpks.dat",
            ),
            _ => self.get("HRIS_LOG", r"D:\Komar\att\lognew.dat"),
        }
        .into()
    }
}
#[derive(Clone, Debug)]
pub struct Settings {
    pub trigger: bool,
    pub channel: String,
    pub batch: i64,
    pub debounce: u64,
    pub recovery: u64,
    pub lease: i32,
    pub retention: i32,
    pub reconcile: u64,
    pub lookback: i64,
    pub poll: u64,
    pub monthly: chrono::NaiveTime,
    pub previous: chrono::NaiveTime,
    pub retry: bool,
    pub retry_max: i32,
}
impl Config {
    pub fn settings(&self) -> Result<Settings> {
        let number = |key: &str, default: u64, min: u64, max: u64| -> Result<u64> {
            let n = self
                .get(key, &default.to_string())
                .parse()
                .with_context(|| format!("Periksa {key}"))?;
            anyhow::ensure!((min..=max).contains(&n), "{key} harus {min}..{max}");
            Ok(n)
        };
        let time = |key: &str, default: &str| {
            chrono::NaiveTime::parse_from_str(&self.get(key, default), "%H:%M")
                .with_context(|| format!("Periksa {key}"))
        };
        let channel = self.get("HRIS_PG_CHANNEL", "hris_attendance");
        anyhow::ensure!(
            (1..=63).contains(&channel.len())
                && channel
                    .bytes()
                    .enumerate()
                    .all(|(i, c)| c.is_ascii_lowercase()
                        || c == b'_'
                        || (i > 0 && c.is_ascii_digit())),
            "HRIS_PG_CHANNEL tidak valid"
        );
        Ok(Settings {
            trigger: match self.get("HRIS_SYNC_MODE", "polling").as_str() {
                "trigger" => true,
                "polling" => false,
                _ => anyhow::bail!("HRIS_SYNC_MODE harus trigger atau polling"),
            },
            channel,
            batch: number("HRIS_QUEUE_BATCH_SIZE", 500, 1, 500)? as i64,
            debounce: number("HRIS_QUEUE_DEBOUNCE_MS", 100, 0, 100)?,
            recovery: number("HRIS_QUEUE_RECOVERY_SECONDS", 30, 1, 300)?,
            lease: number("HRIS_QUEUE_LEASE_SECONDS", 120, 60, 3600)? as i32,
            retention: number("HRIS_QUEUE_RETENTION_DAYS", 30, 1, 3650)? as i32,
            reconcile: number("HRIS_RECONCILE_SECONDS", 300, 10, 86400)?,
            lookback: number("HRIS_DAILY_LOOKBACK_MINUTES", 15, 1, 1440)? as i64,
            poll: number("HRIS_DAILY_POLL_MS", 1000, 250, 60000)?,
            monthly: time("HRIS_MONTHLY_SCHEDULE", "22:00")?,
            previous: time("HRIS_PREVIOUS_MONTH_SCHEDULE", "00:15")?,
            retry: match self.get("HRIS_AUTO_RETRY", "YES").as_str() {
                "YES" => true,
                "NO" => false,
                _ => anyhow::bail!("HRIS_AUTO_RETRY harus YES atau NO"),
            },
            retry_max: number("HRIS_RETRY_MAX_SECONDS", 30, 1, 3600)? as i32,
        })
    }
}
