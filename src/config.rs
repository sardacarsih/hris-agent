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
