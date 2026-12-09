//! Configuración: mismo `config.json` que escribe la versión Python (`{"visible": [...]}`).
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};

pub const DEFAULT_VISIBLE: [&str; 2] = ["g502 x plus", "hyperx-cloud-flight"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub visible: Vec<String>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            visible: DEFAULT_VISIBLE.iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// Ruta de la config: carpeta APPDATA, BateriaBarra, config.json.
pub fn default_path() -> PathBuf {
    let base = match std::env::var_os("APPDATA") {
        Some(b) if !b.is_empty() => PathBuf::from(b),
        _ => home_dir().join("AppData").join("Roaming"),
    };
    base.join("BateriaBarra").join("config.json")
}

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Lee la config; si falta o está corrupta devuelve los valores por defecto.
pub fn load_config(path: &Path) -> Config {
    parse(path).unwrap_or_default()
}

fn parse(path: &Path) -> Option<Config> {
    let text = std::fs::read_to_string(path).ok()?;
    let data: Value = serde_json::from_str(&text).ok()?;
    let list = data.as_object()?.get("visible")?.as_array()?;
    let visible = list
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<String>>>()?;
    Some(Config { visible })
}

/// Guarda de forma atómica (fichero temporal + renombrado): nunca queda un config a medio escribir.
pub fn save_config(cfg: &Config, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut tmp_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "ruta sin nombre de fichero"))?
        .to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let json = serde_json::json!({ "visible": cfg.visible });
    let text = serde_json::to_string_pretty(&json).map_err(io::Error::other)?;
    let result = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TmpDir(PathBuf);
    impl TmpDir {
        fn new(tag: &str) -> TmpDir {
            let p = std::env::temp_dir().join(format!("bb-cfg-{}-{}", tag, std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TmpDir(p)
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn defaults() -> Vec<String> {
        DEFAULT_VISIBLE.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn missing_file_gives_defaults() {
        let d = TmpDir::new("missing");
        assert_eq!(load_config(&d.0.join("nope.json")).visible, defaults());
    }

    #[test]
    fn corrupt_json_gives_defaults() {
        let d = TmpDir::new("corrupt");
        let p = d.0.join("c.json");
        std::fs::write(&p, "{no json").unwrap();
        assert_eq!(load_config(&p).visible, defaults());
    }

    #[test]
    fn wrong_shape_gives_defaults() {
        let d = TmpDir::new("shape");
        let p = d.0.join("c.json");
        for body in [r#"{"visible": 5}"#, r#"{"visible": [1]}"#, "[1]", r#"{"x": []}"#] {
            std::fs::write(&p, body).unwrap();
            assert_eq!(load_config(&p).visible, defaults(), "{body}");
        }
    }

    #[test]
    fn roundtrip() {
        let d = TmpDir::new("round");
        let p = d.0.join("sub").join("c.json");
        save_config(&Config { visible: vec!["a".into()] }, &p).unwrap();
        assert_eq!(load_config(&p).visible, vec!["a".to_string()]);
    }

    #[test]
    fn save_is_atomic_no_tmp_left() {
        let d = TmpDir::new("atomic");
        let p = d.0.join("c.json");
        save_config(&Config { visible: vec!["a".into()] }, &p).unwrap();
        save_config(&Config { visible: vec!["b".into()] }, &p).unwrap();
        assert_eq!(load_config(&p).visible, vec!["b".to_string()]);
        let names: Vec<_> = std::fs::read_dir(&d.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["c.json".to_string()]);
    }

    #[test]
    fn reads_python_written_file_and_same_format() {
        let d = TmpDir::new("py");
        let p = d.0.join("c.json");
        // Tal cual lo escribe json.dumps(..., ensure_ascii=False, indent=2) en Python.
        let py = "{\n  \"visible\": [\n    \"g502 x plus\",\n    \"ratón ñ\"\n  ]\n}";
        std::fs::write(&p, py).unwrap();
        assert_eq!(
            load_config(&p).visible,
            vec!["g502 x plus".to_string(), "ratón ñ".to_string()]
        );
        save_config(&load_config(&p), &p).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), py);
    }

    #[test]
    fn default_path_ends_with_expected_name() {
        let p = default_path();
        assert!(p.ends_with(Path::new("BateriaBarra").join("config.json")));
    }
}
