use crate::{config::Config, model::*};
use anyhow::{Context, Result, ensure};
use reqwest::{
    Url,
    blocking::{Client, multipart},
    redirect::Policy,
};
use serde_json::Value;
use std::time::Duration;

fn endpoint(cfg: &Config, plan: &Plan) -> Result<(Url, Option<String>)> {
    let (url, key) = if plan.mode == Mode::Client {
        (
            cfg.need("HRIS_UPLOAD_URL")?,
            Some(cfg.need("HRIS_UPLOAD_KEY")?),
        )
    } else if plan.modern() {
        (cfg.need("HRIS_API_URL")?, cfg.need("HRIS_API_KEY").ok())
    } else {
        let name = format!("HRIS_KEY_{}", plan.site);
        (
            cfg.need("HRIS_LEGACY_URL")?,
            Some(cfg.need(&name).or_else(|_| cfg.need("HRIS_LEGACY_KEY"))?),
        )
    };
    let url = Url::parse(&url)?;
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1")),
        "Gunakan HTTPS untuk API"
    );
    Ok((url, key))
}
fn client(url: &Url, seconds: u64) -> Result<Client> {
    let mut builder = Client::builder();
    if url.host_str() == Some("127.0.0.1") {
        builder = builder.no_proxy();
    }
    Ok(builder
        .timeout(Duration::from_secs(seconds))
        .redirect(Policy::none())
        .build()?)
}
pub fn check(cfg: &Config, plan: &Plan) -> Result<()> {
    let (url, key) = endpoint(cfg, plan)?;
    let mut req = client(&url, 10)?.head(url);
    if let Some(key) = key {
        req = req.header("X-API-Key", key);
    }
    let status = req
        .send()
        .map_err(|e| e.without_url())
        .context("Pemeriksaan API gagal")?
        .status();
    ensure!(
        status.is_success() || matches!(status.as_u16(), 405 | 501),
        "Pemeriksaan API HTTP {status}"
    );
    Ok(())
}
fn accepted(bytes: &[u8], modern: bool) -> Result<()> {
    let text = std::str::from_utf8(bytes)?.trim();
    if !modern
        && matches!(
            text.to_ascii_lowercase().as_str(),
            "ok" | "success" | "true" | "1"
        )
    {
        return Ok(());
    }
    let data: Value = serde_json::from_str(text).context("Balasan API tidak dikenali")?;
    for key in ["error", "errors"] {
        if let Some(err) = data.get(key) {
            ensure!(
                err.is_null()
                    || err == false
                    || err == 0
                    || err == ""
                    || err.as_array().is_some_and(Vec::is_empty),
                "API melaporkan kesalahan"
            );
        }
    }
    let mut found = false;
    for v in ["status", "success"].iter().filter_map(|k| data.get(*k)) {
        found = true;
        ensure!(
            v == true
                || v == 1
                || v.as_str().is_some_and(|s| matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "true" | "success" | "ok" | "1"
                )),
            "API menolak data"
        );
    }
    ensure!(found, "Balasan API tidak memuat status");
    Ok(())
}
pub fn send(cfg: &Config, plan: &Plan, rows: &[Summary], file: Option<Vec<u8>>) -> Result<()> {
    let (url, key) = endpoint(cfg, plan)?;
    let mut post = client(&url, if file.is_some() { 30 } else { 100 })?.post(url);
    if let Some(key) = key {
        post = post.header("X-API-Key", key)
    }
    if let Some(data) = file {
        ensure!(plan.mode == Mode::Client && !data.is_empty(), "Log kosong");
        let part = multipart::Part::bytes(data).file_name("lognewclient.dat");
        post = post.multipart(multipart::Form::new().part("file", part));
    } else {
        ensure!(!rows.is_empty(), "Rekap kosong, pengiriman dibatalkan");
        post = post.json(&payload(plan, rows));
    }
    let res = post
        .send()
        .map_err(|e| e.without_url())
        .context("Koneksi HTTP gagal")?;
    ensure!(res.status().is_success(), "HTTP {}", res.status());
    accepted(&res.bytes().map_err(|e| e.without_url())?, plan.modern())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn api_result() {
        assert!(accepted(br#"{"status":"true"}"#, true).is_ok());
        assert!(accepted(br#"{"status":false}"#, false).is_err());
        assert!(accepted(b"ok", true).is_err());
        assert!(accepted(b"OK", false).is_ok());
        for bad in [
            "",
            "<html>",
            "failed",
            r#"{"error":"failed"}"#,
            r#"{"status":true,"success":false}"#,
            r#"{"error":"failed","success":true}"#,
            "{}",
        ] {
            assert!(accepted(bad.as_bytes(), false).is_err());
        }
        for (mode, site) in [
            (Mode::Client, ""),
            (Mode::Estate, "KSKPKS"),
            (Mode::Estate, "FSKPKS"),
        ] {
            let cfg = Config::fixture(&[
                ("HRIS_API_URL", ""),
                ("HRIS_LEGACY_URL", ""),
                ("HRIS_UPLOAD_URL", ""),
            ]);
            assert!(endpoint(&cfg, &Plan::today(mode, site)).is_err());
        }
    }
}
