//! `quetz`: CLI sobre `quetz-core`. Aquí vive toda la E/S.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use quetz_core::synth::{self, SAMPLE_RATE};
use quetz_core::{Manifest, STACK_BYTES, Score};

const USAGE: &str = "uso:
  quetz check <archivo.qtz>
  quetz score <archivo.qtz> [-o <salida.json>] [--seed N]
  quetz render <archivo.qtz> -o <salida.wav> [--seed N]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // La evaluación es recursiva y el hilo principal de Windows solo tiene 1 MB de pila.
    let worker = std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(move || run(args))
        .expect("no se pudo crear el hilo de evaluación");
    let result = worker
        .join()
        .unwrap_or_else(|_| Err("error interno de quetz".into()));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

/// Saca `--seed N` de los argumentos; sin él, la semilla es 0.
fn take_seed(args: &mut Vec<String>) -> Result<u64, String> {
    let Some(i) = args.iter().position(|a| a == "--seed") else {
        return Ok(0);
    };
    let value = args
        .get(i + 1)
        .and_then(|v| v.parse().ok())
        .ok_or("`--seed` necesita un entero de 0 a 18446744073709551615")?;
    args.drain(i..=i + 1);
    Ok(value)
}

fn run(mut args: Vec<String>) -> Result<(), String> {
    let seed = take_seed(&mut args)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["check", file] => {
            let (_, score) = load(Path::new(file), seed)?;
            println!(
                "ok: {} eventos, {:.0} ms",
                score.events.len(),
                score.length_ms
            );
            Ok(())
        }
        ["score", file] => {
            let (manifest, score) = load(Path::new(file), seed)?;
            println!("{}", score_json(&manifest, &score));
            Ok(())
        }
        ["score", file, "-o", out] | ["score", "-o", out, file] => {
            let (manifest, score) = load(Path::new(file), seed)?;
            let json = score_json(&manifest, &score) + "\n";
            std::fs::write(out, json).map_err(|e| format!("no pude escribir {out}: {e}"))?;
            println!("{out}: {} eventos", score.events.len());
            Ok(())
        }
        ["render", file, "-o", out] | ["render", "-o", out, file] => {
            let (manifest, score) = load(Path::new(file), seed)?;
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

fn load(file: &Path, seed: u64) -> Result<(Manifest, Score), String> {
    let src = read(file)?;
    let manifest_path = find_manifest(file).ok_or_else(|| {
        format!(
            "no encontré quetz.toml junto a {} ni en carpetas superiores",
            file.display()
        )
    })?;
    let manifest_src = read(&manifest_path)?;
    let manifest_name = manifest_path.display().to_string();
    let file_name = file.display().to_string();
    quetz_core::compile(&manifest_name, &manifest_src, &file_name, &src, seed)
        .map_err(|d| d.to_string())
}

fn score_json(manifest: &Manifest, score: &Score) -> String {
    let export = quetz_core::export::export(manifest, score);
    serde_json::to_string_pretty(&export).expect("la partitura siempre se puede serializar")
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
