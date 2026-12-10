//! Configuration: same `config.json` the Python version wrote (`{"visible": [...]}`), plus the
//! optional `language` ("auto" | "en" | "es").
//!
//! Without a `visible` list (first run, or a missing or corrupt file) the widget is in automatic
//! mode: it shows the devices it finds. The list is written as soon as the user picks devices
//! from the menu.
use dsw_core::i18n::Language;
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};

/// Folder name under %APPDATA% used by the current version.
const APP_DIR: &str = "DevicesStatusWidget";
/// Folder name under %APPDATA% used by the old (Spanish-named) version.
const LEGACY_APP_DIR: &str = "BateriaBarra";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// Ids the user chose to show, in order. `None` = not chosen yet: show what is detected.
    pub visible: Option<Vec<String>>,
    pub language: Language,
}

fn appdata_dir() -> PathBuf {
    match std::env::var_os("APPDATA") {
        Some(b) if !b.is_empty() => PathBuf::from(b),
        _ => home_dir().join("AppData").join("Roaming"),
    }
}

/// Config path: APPDATA folder, DevicesStatusWidget, config.json.
pub fn default_path() -> PathBuf {
    appdata_dir().join(APP_DIR).join("config.json")
}

/// Config path of the old version: APPDATA folder, BateriaBarra, config.json.
pub fn legacy_default_path() -> PathBuf {
    appdata_dir().join(LEGACY_APP_DIR).join("config.json")
}

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// One-time migration: if `new` does not exist and `legacy` does, copy it (the old file is kept).
/// Returns whether it copied.
pub fn migrate_legacy(new: &Path, legacy: &Path) -> io::Result<bool> {
    if new.exists() || !legacy.is_file() {
        return Ok(false);
    }
    if let Some(parent) = new.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::copy(legacy, new)?;
    Ok(true)
}

/// `migrate_legacy` with the real paths (`legacy_default_path` -> `default_path`).
pub fn migrate_legacy_default() -> io::Result<bool> {
    migrate_legacy(&default_path(), &legacy_default_path())
}

/// Reads the config; if it is missing or corrupt returns the defaults (automatic mode).
pub fn load_config(path: &Path) -> Config {
    parse(path).unwrap_or_default()
}

fn parse(path: &Path) -> Option<Config> {
    let text = std::fs::read_to_string(path).ok()?;
    let data: Value = serde_json::from_str(&text).ok()?;
    let obj = data.as_object()?;
    // Missing or malformed list -> None (automatic mode).
    let visible = obj.get("visible").and_then(Value::as_array).and_then(|list| {
        list.iter().map(|v| v.as_str().map(str::to_owned)).collect::<Option<Vec<String>>>()
    });
    // Missing, non-string or unknown language -> Auto.
    let language = obj
        .get("language")
        .and_then(Value::as_str)
        .and_then(Language::from_code)
        .unwrap_or_default();
    Some(Config { visible, language })
}

/// Saves atomically (temp file + rename): a half-written config is never left behind.
pub fn save_config(cfg: &Config, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut tmp_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?
        .to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let mut json = serde_json::json!({ "language": cfg.language.code() });
    if let Some(visible) = &cfg.visible {
        json["visible"] = serde_json::json!(visible);
    }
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
            let p = std::env::temp_dir().join(format!("dsw-cfg-{}-{}", tag, std::process::id()));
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


    fn cfg(visible: &[&str], language: Language) -> Config {
        Config { visible: Some(visible.iter().map(|s| s.to_string()).collect()), language }
    }

    #[test]
    fn missing_file_gives_automatic_mode() {
        let d = TmpDir::new("missing");
        let c = load_config(&d.0.join("nope.json"));
        assert_eq!(c.visible, None);
        assert_eq!(c.language, Language::Auto);
    }

    #[test]
    fn corrupt_json_gives_defaults() {
        let d = TmpDir::new("corrupt");
        let p = d.0.join("c.json");
        std::fs::write(&p, "{no json").unwrap();
        assert_eq!(load_config(&p), Config::default());
    }

    #[test]
    fn wrong_shape_gives_automatic_mode() {
        let d = TmpDir::new("shape");
        let p = d.0.join("c.json");
        for body in [r#"{"visible": 5}"#, r#"{"visible": [1]}"#, "[1]", r#"{"x": []}"#] {
            std::fs::write(&p, body).unwrap();
            assert_eq!(load_config(&p).visible, None, "{body}");
        }
        // A malformed list does not lose a valid language.
        std::fs::write(&p, r#"{"visible": 5, "language": "es"}"#).unwrap();
        assert_eq!(load_config(&p), Config { visible: None, language: Language::Es });
    }

    #[test]
    fn empty_list_is_a_choice_not_automatic_mode() {
        let d = TmpDir::new("empty");
        let p = d.0.join("c.json");
        std::fs::write(&p, r#"{"visible": []}"#).unwrap();
        assert_eq!(load_config(&p).visible, Some(vec![]));
    }

    #[test]
    fn automatic_mode_survives_saving_the_language() {
        let d = TmpDir::new("auto");
        let p = d.0.join("c.json");
        let c = Config { visible: None, language: Language::Es };
        save_config(&c, &p).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("visible"));
        assert_eq!(load_config(&p), c);
    }

    #[test]
    fn roundtrip() {
        let d = TmpDir::new("round");
        let p = d.0.join("sub").join("c.json");
        save_config(&cfg(&["a"], Language::Es), &p).unwrap();
        assert_eq!(load_config(&p), cfg(&["a"], Language::Es));
    }

    #[test]
    fn save_is_atomic_no_tmp_left() {
        let d = TmpDir::new("atomic");
        let p = d.0.join("c.json");
        save_config(&cfg(&["a"], Language::Auto), &p).unwrap();
        save_config(&cfg(&["b"], Language::Auto), &p).unwrap();
        assert_eq!(load_config(&p).visible, Some(vec!["b".to_string()]));
        let names: Vec<_> = std::fs::read_dir(&d.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["c.json".to_string()]);
    }

    #[test]
    fn reads_python_written_file() {
        let d = TmpDir::new("py");
        let p = d.0.join("c.json");
        // Exactly as Python's json.dumps(..., ensure_ascii=False, indent=2) writes it.
        let py = "{\n  \"visible\": [\n    \"g502 x plus\",\n    \"ratón ñ\"\n  ]\n}";
        std::fs::write(&p, py).unwrap();
        let c = load_config(&p);
        assert_eq!(c.visible, Some(vec!["g502 x plus".to_string(), "ratón ñ".to_string()]));
        assert_eq!(c.language, Language::Auto);
        // Saving keeps the same format and only adds the language.
        save_config(&c, &p).unwrap();
        // serde_json writes keys alphabetically; the visible list keeps the same layout.
        let expected = concat!(
            "{\n",
            "  \"language\": \"auto\",\n",
            "  \"visible\": [\n",
            "    \"g502 x plus\",\n",
            "    \"ratón ñ\"\n",
            "  ]\n",
            "}"
        );
        assert_eq!(std::fs::read_to_string(&p).unwrap(), expected);
    }

    #[test]
    fn language_codes_load_and_save() {
        let d = TmpDir::new("lang");
        let p = d.0.join("c.json");
        for (body, want) in [
            (r#"{"visible": [], "language": "en"}"#, Language::En),
            (r#"{"visible": [], "language": "es"}"#, Language::Es),
            (r#"{"visible": [], "language": "auto"}"#, Language::Auto),
            (r#"{"visible": []}"#, Language::Auto),
            (r#"{"visible": [], "language": "fr"}"#, Language::Auto),
            (r#"{"visible": [], "language": 3}"#, Language::Auto),
        ] {
            std::fs::write(&p, body).unwrap();
            assert_eq!(load_config(&p).language, want, "{body}");
        }
        for l in Language::ALL {
            save_config(&cfg(&["x"], l), &p).unwrap();
            let text = std::fs::read_to_string(&p).unwrap();
            assert!(text.contains(&format!("\"language\": \"{}\"", l.code())), "{text}");
            assert_eq!(load_config(&p).language, l);
        }
    }

    #[test]
    fn default_path_ends_with_expected_name() {
        assert!(default_path().ends_with(Path::new("DevicesStatusWidget").join("config.json")));
        assert!(legacy_default_path().ends_with(Path::new("BateriaBarra").join("config.json")));
    }

    #[test]
    fn migrate_legacy_copies_once_and_keeps_old() {
        let d = TmpDir::new("mig");
        let old = d.0.join("old").join("config.json");
        let new = d.0.join("new").join("config.json");
        // Nothing to migrate.
        assert!(!migrate_legacy(&new, &old).unwrap());
        assert!(!new.exists());
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, r#"{"visible": ["a"]}"#).unwrap();
        assert!(migrate_legacy(&new, &old).unwrap());
        assert!(old.exists());
        assert_eq!(load_config(&new), cfg(&["a"], Language::Auto));
        // Existing new config is never overwritten.
        std::fs::write(&old, r#"{"visible": ["b"]}"#).unwrap();
        assert!(!migrate_legacy(&new, &old).unwrap());
        assert_eq!(load_config(&new).visible, Some(vec!["a".to_string()]));
    }
}
