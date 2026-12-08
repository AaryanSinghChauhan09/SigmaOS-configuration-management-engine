#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! sigmaos-cfgm — layered config CLI.
//!
//! Usage:
//!   sigmaos-cfgm get <conf> <key>        # resolved value (drop-ins applied)
//!   sigmaos-cfgm set <conf> <key> <val>  # print updated file snippet
//!   sigmaos-cfgm list <conf>             # all resolved settings
//!   sigmaos-cfgm diff <a.conf> <b.conf>
//!   sigmaos-cfgm validate <conf>
//!   sigmaos-cfgm render <conf>           # INI render of resolved config

use configuration_management_engine as lib;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: sigmaos-cfgm <get|set|list|diff|validate|render> ...");
        return ExitCode::from(2);
    }
    match args[1].as_str() {
        "get" => {
            if args.len() < 4 {
                return ExitCode::from(2);
            }
            let cfg = lib::load(Path::new(&args[2]));
            match lib::get(&cfg, &args[3]) {
                Some(s) => {
                    println!("{}", s.value);
                    eprintln!("# source: {}", s.source.display());
                    ExitCode::SUCCESS
                }
                None => {
                    eprintln!("{}: key not found", args[3]);
                    ExitCode::FAILURE
                }
            }
        }
        "list" => {
            let cfg = lib::load(Path::new(&args[2]));
            for (k, s) in &cfg.settings {
                println!("{k} = {}    # {}", s.value, s.source.display());
            }
            println!("# {} setting(s)", cfg.settings.len());
            ExitCode::SUCCESS
        }
        "diff" => {
            if args.len() < 4 {
                return ExitCode::from(2);
            }
            let a = lib::load(Path::new(&args[2]));
            let b = lib::load(Path::new(&args[3]));
            let d = lib::diff(&a, &b);
            for (k, va, vb) in &d {
                println!("{k}: {:?} → {:?}", va, vb);
            }
            println!("# {} difference(s)", d.len());
            ExitCode::SUCCESS
        }
        "validate" => {
            let v = lib::validate(Path::new(&args[2]));
            if v.is_empty() {
                println!("{}: OK", args[2]);
                ExitCode::SUCCESS
            } else {
                for w in &v {
                    println!("WARN {w}");
                }
                ExitCode::from(1)
            }
        }
        "render" => {
            let cfg = lib::load(Path::new(&args[2]));
            print!("{}", lib::render_ini(&cfg));
            ExitCode::SUCCESS
        }
        "set" => {
            if args.len() < 5 {
                eprintln!("usage: sigmaos-cfgm set <conf> <key> <value>");
                return ExitCode::from(2);
            }
            // Append as a drop-in (non-destructive, systemd-style).
            let base = Path::new(&args[2]);
            let stem = base.file_stem().and_then(|s| s.to_str()).unwrap_or("conf");
            let dd = base
                .parent()
                .unwrap_or(Path::new("."))
                .join(format!("{stem}.d"));
            let _ = std::fs::create_dir_all(&dd);
            let dropin = dd.join("99-sigmaos.conf");
            let line = format!("{}={}\n", args[3], args[4]);
            let mut content = std::fs::read_to_string(&dropin).unwrap_or_default();
            if let Some(pos) = content.find(&format!("{}=", args[3])) {
                let end = content[pos..]
                    .find('\n')
                    .map(|n| pos + n + 1)
                    .unwrap_or(content.len());
                content.replace_range(pos..end, &line);
            } else {
                content.push_str(&line);
            }
            match std::fs::write(&dropin, content) {
                Ok(()) => {
                    println!("wrote {}", dropin.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{}: {e}", dropin.display());
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("usage: sigmaos-cfgm <get|set|list|diff|validate|render> ...");
            ExitCode::from(2)
        }
    }
}
