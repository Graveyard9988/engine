use plugin_analyzer::{
    analyze, diff, disassemble_dex, disassemble_pyc, Decision, Report, MAX_BYTES,
};
use std::{fs::File, io::Read, process::ExitCode};

fn read(path: &str, cap: usize) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("input is not a regular file".into());
    }
    let f = File::open(path).map_err(|e| e.to_string())?;
    let mut b = vec![];
    f.take((cap + 1) as u64)
        .read_to_end(&mut b)
        .map_err(|e| e.to_string())?;
    if b.len() > cap {
        return Err("input exceeds limit".into());
    }
    Ok(b)
}

fn read_report(path: &str) -> Result<Report, String> {
    let b = read(path, 8 * 1024 * 1024)?;
    let json = b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&b);
    let r: Report = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    if !r.is_consistent() {
        return Err("inconsistent report".into());
    }
    Ok(r)
}

#[cfg(not(target_os = "android"))]
fn run_external_decompiler(tool: &str, args: &[&str], file: &str) -> Result<ExitCode, String> {
    let meta = std::fs::metadata(file).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("input is not a regular file".into());
    }
    let out = std::process::Command::new(tool)
        .args(args)
        .arg(file)
        .output()
        .map_err(|e| format!("failed to start external tool {tool}: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    print!("{}", String::from_utf8_lossy(&out.stdout));
    Ok(ExitCode::SUCCESS)
}

fn usage() -> &'static str {
    "usage: plugin-analyzer FILE | plugin-analyzer --disassemble FILE | plugin-analyzer diff OLD.json NEW.json"
}

fn run() -> Result<ExitCode, String> {
    let a: Vec<_> = std::env::args().skip(1).collect();
    match a.as_slice() {
        [p] if p == "--version" => {
            println!("plugin-analyzer {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        [p] if p == "--help" || p == "-h" => {
            println!("{}", usage());
            Ok(ExitCode::SUCCESS)
        }
        [flag, p] if flag == "--disassemble" => {
            let bytes = read(p, MAX_BYTES)?;
            let text = if bytes.starts_with(b"dex\n") {
                disassemble_dex(&bytes)?
            } else {
                disassemble_pyc(&bytes)?
            };
            print!("{text}");
            Ok(ExitCode::SUCCESS)
        }
        #[cfg(not(target_os = "android"))]
        [flag, tool, p] if flag == "--jadx" => {
            let out_dir =
                std::env::temp_dir().join(format!("plugin-analyzer-jadx-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&out_dir);
            let out_str = out_dir.to_string_lossy().into_owned();
            run_external_decompiler(tool, &["--no-res", "-d", &out_str], p)
        }
        #[cfg(not(target_os = "android"))]
        [flag, tool, p] if flag == "--pycdc" => run_external_decompiler(tool, &[], p),
        [p] => {
            let bytes = read(p, MAX_BYTES)?;
            let started = std::time::Instant::now();
            let r = analyze(p, &bytes);
            eprintln!(
                "decision={:?} findings={} artifacts={} elapsed_ms={}",
                r.decision,
                r.findings.len(),
                r.artifacts.len(),
                started.elapsed().as_millis()
            );
            println!(
                "{}",
                serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?
            );
            Ok(ExitCode::from(match r.decision {
                Decision::NoFindings => 0,
                Decision::Review => 1,
                Decision::Block => 2,
                Decision::Incomplete => 3,
            }))
        }
        [cmd, x, y] if cmd == "diff" => {
            let old: Report = read_report(x)?;
            let new: Report = read_report(y)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&diff(&old, &new)).map_err(|e| e.to_string())?
            );
            Ok(ExitCode::SUCCESS)
        }
        _ => Err(usage().into()),
    }
}

fn main() -> ExitCode {
    run().unwrap_or_else(|e| {
        eprintln!("{e}");
        ExitCode::from(3)
    })
}
