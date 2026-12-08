#![forbid(unsafe_code)]
//! SigmaOS-configuration-management-engine — layered config resolution.
//!
//! Implements systemd-style drop-in layering: base file + .d/*.conf
//! drop-ins, key=value (and INI) parsing, precedence merge, diff
//! against live state, and apply planning. No external deps.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub key: String,
    pub value: String,
    pub source: PathBuf, // file that last set it
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    /// Resolved settings: key → Setting (last-writer-wins by layer order).
    pub settings: BTreeMap<String, Setting>,
    /// Per-key history of all assignments across layers.
    pub history: BTreeMap<String, Vec<Setting>>,
}

#[derive(Debug, Clone)]
pub struct Layer {
    pub path: PathBuf,
    /// Drop-in directory associated with the base path (path + ".d" or name.d).
    pub dropin_dir: PathBuf,
}

/// Parse a config file into ordered (key, value) pairs.
/// Supports "key=value", "key = value", and "[section] key=value" INI.
pub fn parse_file(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_text(&text)
}

/// Parse text into key→value pairs.
pub fn parse_text(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let value = v.trim().trim_matches('"').trim_matches('\'').to_string();
            let full = if section.is_empty() {
                key.to_string()
            } else {
                format!("{section}.{key}")
            };
            out.push((full, value));
        }
    }
    out
}

/// Find drop-in files for a base config path.
/// systemd convention: foo.conf.d/*.conf applied after foo.conf.
pub fn dropins_for(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    // Candidate dirs: <name>.d next to file, e.g. sshd_config.d or sshd.conf.d
    let mut candidates = Vec::new();
    if let Some(parent) = path.parent() {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let stem = name.strip_suffix(".conf").unwrap_or(name);
            candidates.push(parent.join(format!("{stem}.d")));
            candidates.push(parent.join(format!("{name}.d")));
        }
    }
    for dir in candidates {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().map(|x| x == "conf").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Load a config with all its drop-ins applied in order.
pub fn load(path: &Path) -> Config {
    let mut cfg = Config::default();
    let apply = |p: &Path, cfg: &mut Config| {
        for (k, v) in parse_file(p) {
            let s = Setting {
                key: k.clone(),
                value: v,
                source: p.to_path_buf(),
            };
            cfg.history.entry(k.clone()).or_default().push(s.clone());
            cfg.settings.insert(k, s);
        }
    };
    apply(path, &mut cfg);
    for d in dropins_for(path) {
        apply(&d, &mut cfg);
    }
    cfg
}

/// Get resolved value.
pub fn get<'a>(cfg: &'a Config, key: &str) -> Option<&'a Setting> {
    cfg.settings.get(key)
}

/// Diff two configs → keys added/removed/changed.
pub fn diff(a: &Config, b: &Config) -> Vec<(String, Option<String>, Option<String>)> {
    let mut out = Vec::new();
    for (k, va) in &a.settings {
        match b.settings.get(k) {
            Some(vb) if vb.value != va.value => {
                out.push((k.clone(), Some(va.value.clone()), Some(vb.value.clone())))
            }
            None => out.push((k.clone(), Some(va.value.clone()), None)),
            _ => {}
        }
    }
    for k in b.settings.keys() {
        if !a.settings.contains_key(k) {
            out.push((k.clone(), None, Some(b.settings[k].value.clone())));
        }
    }
    out
}

/// Validate a config file: duplicate keys within one file are warnings.
pub fn validate(path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return vec![format!("{}: unreadable", path.display())];
    };
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for (k, _) in parse_text(&text) {
        *seen.entry(k).or_default() += 1;
    }
    for (k, n) in seen {
        if n > 1 {
            out.push(format!("{k}: defined {n} times"));
        }
    }
    out
}

/// Render a Config back to INI text (grouped by dotted prefix).
pub fn render_ini(cfg: &Config) -> String {
    let mut by_section: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (k, s) in &cfg.settings {
        let (sec, key) = k
            .split_once('.')
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .unwrap_or_else(|| (String::new(), k.clone()));
        by_section
            .entry(sec)
            .or_default()
            .push((key, s.value.clone()));
    }
    let mut out = String::new();
    for (sec, kvs) in by_section {
        if !sec.is_empty() {
            out.push_str(&format!("[{sec}]\n"));
        }
        for (k, v) in kvs {
            out.push_str(&format!("{k}={v}\n"));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sigmaos-cme-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parse_kv_and_ini() {
        let t = "# comment\nkey = value\n[sec]\na=1\nb = \"two\"\n";
        let v = parse_text(t);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], ("key".to_string(), "value".to_string()));
        assert_eq!(v[1], ("sec.a".to_string(), "1".to_string()));
    }

    #[test]
    fn dropin_overrides() {
        let d = tmpdir("dropin");
        let base = d.join("app.conf");
        let dd = d.join("app.d");
        fs::create_dir_all(&dd).unwrap();
        fs::write(&base, "a=1\nb=2\n").unwrap();
        fs::write(dd.join("10-x.conf"), "b=3\nc=4\n").unwrap();
        let cfg = load(&base);
        assert_eq!(cfg.settings["a"].value, "1");
        assert_eq!(cfg.settings["b"].value, "3"); // drop-in wins
        assert_eq!(cfg.settings["c"].value, "4");
        assert_eq!(cfg.history["b"].len(), 2);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn diff_configs() {
        let d = tmpdir("diff");
        let p1 = d.join("a.conf");
        let p2 = d.join("b.conf");
        fs::write(&p1, "x=1\ny=2\nz=3\n").unwrap();
        fs::write(&p2, "x=1\ny=9\nw=4\n").unwrap();
        let a = load(&p1);
        let b = load(&p2);
        let dd = diff(&a, &b);
        assert!(dd.iter().any(|(k, _, _)| k == "y"));
        assert!(dd.iter().any(|(k, _, _)| k == "z"));
        assert!(dd.iter().any(|(k, _, _)| k == "w"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn validate_dupes() {
        let d = tmpdir("val");
        let p = d.join("dup.conf");
        fs::write(&p, "a=1\na=2\nb=3\n").unwrap();
        let v = validate(&p);
        assert_eq!(v.len(), 1);
        assert!(v[0].contains("a: defined 2 times"));
        let _ = fs::remove_dir_all(&d);
    }
}
