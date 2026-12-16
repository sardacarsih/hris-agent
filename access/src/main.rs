//! Built for i686 so a 64-bit desktop can read a Jet .mdb through the Windows 32-bit driver.
use anyhow::{Context, Result, bail, ensure};
use odbc_api::{ConnectionOptions, Cursor, Environment};
use std::{env, path::Path};

fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    ensure!(
        args.len() == 3,
        "hris-access <path.mdb> <count-client|count-estate|client|estate>"
    );
    let path = &args[1];
    ensure!(
        Path::new(path).is_file() && !path.contains([';', '{', '}']),
        "Lokasi MDB tidak valid"
    );
    let env = Environment::new()?;
    let db = [
        "Microsoft Access Driver (*.mdb, *.accdb)",
        "Microsoft Access Driver (*.mdb)",
    ]
    .into_iter()
    .find_map(|driver| {
        env.connect_with_connection_string(
            &format!("Driver={{{driver}}};DBQ={path};ReadOnly=1;Exclusive=0;"),
            ConnectionOptions::default(),
        )
        .ok()
    })
    .context("Tidak dapat membuka MDB. Periksa driver Access ODBC, izin, dan lokasi berkas.")?;
    let op = args[2].as_str();
    let days = match op {
        "estate" | "count-estate" => 4,
        "client" | "count-client" => 1,
        _ => bail!("Operasi tidak dikenal"),
    };
    let count = op.starts_with("count-");
    let fields = if count {
        "COUNT(*)"
    } else {
        "u.Badgenumber, c.CHECKTIME, c.SENSORID, c.VERIFYCODE, u.[Name]"
    };
    let order = if count {
        ""
    } else {
        " ORDER BY c.CHECKTIME, u.Badgenumber"
    };
    let sql = format!(
        "SELECT {fields}
        FROM CHECKINOUT c INNER JOIN USERINFO u ON c.USERID=u.USERID
        WHERE c.CHECKTIME >= Date()-{days} AND c.CHECKTIME < Date()+1{order}"
    );
    let mut cur = db
        .execute(&sql, (), None)?
        .context("Tidak ada hasil ODBC")?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    use std::io::Write;
    while let Some(mut row) = cur.next_row()? {
        let mut fields = Vec::new();
        for i in 1..=if count { 1 } else { 5 } {
            let mut data = Vec::new();
            row.get_wide_text(i, &mut data)?;
            fields.push(String::from_utf16(&data)?);
        }
        if count {
            writeln!(out, "{}", fields[0])?
        } else {
            serde_json::to_writer(&mut out, &fields)?;
            writeln!(out)?;
        }
    }
    out.flush()?;
    Ok(())
}
