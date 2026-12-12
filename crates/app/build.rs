//! Validate both embedded catalogs once, keeping the CLI free of runtime catalog parsing.
use std::{collections::BTreeMap, env, error::Error, fs, path::PathBuf};
type Catalog = BTreeMap<String, String>;

fn flatten(prefix: &str, table: toml::Table, out: &mut Catalog) -> Result<(), String> {
    for (k, v) in table {
        let key = format!("{prefix}{k}");
        match v {
            toml::Value::Table(sub) => flatten(&format!("{key}."), sub, out)?,
            toml::Value::String(s) if !out.contains_key(&key) => {
                out.insert(key, s);
            }
            _ => return Err(format!("invalid or duplicate translation {key}")),
        }
    }
    Ok(())
}

fn load(name: &str) -> Result<Catalog, Box<dyn Error>> {
    let path = format!("locales/{name}.toml");
    println!("cargo:rerun-if-changed={path}");
    let mut out = Catalog::new();
    flatten("", toml::from_str(&fs::read_to_string(path)?)?, &mut out)?;
    Ok(out)
}

fn main() -> Result<(), Box<dyn Error>> {
    let (en, zh) = (load("en")?, load("zh-CN")?);
    assert!(en.keys().eq(zh.keys()), "locale keys differ");
    let rows: Vec<_> = en.iter().map(|(key, v)| (key, [v, &zh[key]])).collect();
    let file = PathBuf::from(env::var("OUT_DIR")?).join("catalog.rs");
    fs::write(file, format!("&{rows:?}"))?;
    Ok(())
}
