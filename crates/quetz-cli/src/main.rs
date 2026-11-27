//! `quetz`: CLI sobre `quetz-core`. Aquí vive toda la E/S.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use quetz_core::synth::{self, SAMPLE_RATE};
use quetz_core::{Manifest, Score};

const USAGE: &str = "uso:
  quetz check <archivo.qtz>
  quetz render <archivo.qtz> -o <salida.wav>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["check", file] => {
            let (_, score) = load(Path::new(file))?;
            println!(
                "ok: {} eventos, {:.0} ms",
                score.events.len(),
                score.length_ms
            );
            Ok(())
        }
        ["render", file, "-o", out] | ["render", "-o", out, file] => {
            let (manifest, score) = load(Path::new(file))?;
            write_wav(Path::new(out), &synth::render(&score, &manifest))?;
            println!("{out}: {:.1} s", score.length_ms / 1000.0);
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    }
}

/// Busca `quetz.toml` en la carpeta del archivo y en las superiores (RF-01).
fn find_manifest(file: &Path) -> Option<PathBuf> {
    let dir = std::path::absolute(file).ok()?;
    dir.ancestors()
        .skip(1)
        .map(|d| d.join("quetz.toml"))
        .find(|p| p.is_file())
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("no pude leer {}: {e}", path.display()))
}

fn load(file: &Path) -> Result<(Manifest, Score), String> {
    let src = read(file)?;
    let manifest_path = find_manifest(file).ok_or_else(|| {
        format!(
            "no encontré quetz.toml junto a {} ni en carpetas superiores",
            file.display()
        )
    })?;
    let manifest_src = read(&manifest_path)?;
    let manifest_name = manifest_path.display().to_string();
    quetz_core::compile(
        &manifest_name,
        &manifest_src,
        &file.display().to_string(),
        &src,
    )
    .map_err(|d| d.to_string())
}

fn write_wav(path: &Path, pcm: &[i16]) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let fail = |e: hound::Error| format!("no pude escribir {}: {e}", path.display());
    let mut w = hound::WavWriter::create(path, spec).map_err(fail)?;
    for s in pcm {
        w.write_sample(*s).map_err(fail)?;
    }
    w.finalize().map_err(fail)
}
