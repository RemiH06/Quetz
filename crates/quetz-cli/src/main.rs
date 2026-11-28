//! `quetz`: CLI sobre `quetz-core`. Aquí vive toda la E/S.

mod lsp;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use quetz_core::synth;
use quetz_core::{Manifest, STACK_BYTES, Score};

const USAGE: &str = "uso:
  quetz check <archivo.qtz>
  quetz score <archivo.qtz> [-o <salida.json>] [--seed N]
  quetz render <archivo.qtz> -o <salida.wav> [--seed N]
  quetz lsp                      (servidor para editores, por stdin/stdout)";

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
        ["lsp"] => lsp::run(),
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

fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("no pude leer {}: {e}", path.display()))
}

/// Ruta de `file` relativa a `root`, con `/`, como la espera `quetz-core`.
fn relative(root: &Path, file: &Path) -> Option<String> {
    let rel = std::path::absolute(file)
        .ok()?
        .strip_prefix(root)
        .ok()?
        .to_path_buf();
    let parts: Vec<_> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some(parts.join("/"))
}

fn load(file: &Path, seed: u64) -> Result<(Manifest, Score), String> {
    let manifest_path = find_manifest(file).ok_or_else(|| {
        format!(
            "no encontré quetz.toml junto a {} ni en carpetas superiores",
            file.display()
        )
    })?;
    let root = manifest_path
        .parent()
        .expect("quetz.toml está en una carpeta")
        .to_path_buf();
    let manifest_src = read_text(&manifest_path)?;
    let main = relative(&root, file)
        .ok_or_else(|| format!("no pude ubicar {} dentro del proyecto", file.display()))?;
    // Los errores citan las rutas como las escribió el usuario: `examples/demo.qtz`, no `demo.qtz`.
    let shown = file.display().to_string().replace('\\', "/");
    let display_prefix = shown.strip_suffix(main.as_str()).unwrap_or("").to_string();
    let read = |rel: &str| std::fs::read(root.join(rel)).map_err(|e| e.to_string());
    let project = quetz_core::Project {
        manifest_src: &manifest_src,
        main: &main,
        seed,
        display_prefix: &display_prefix,
        read: &read,
    };
    quetz_core::compile_project(&project).map_err(|d| d.to_string())
}

fn score_json(manifest: &Manifest, score: &Score) -> String {
    let export = quetz_core::export::export(manifest, score);
    serde_json::to_string_pretty(&export).expect("la partitura siempre se puede serializar")
}

fn write_wav(path: &Path, pcm: &[i16]) -> Result<(), String> {
    std::fs::write(path, synth::encode_wav(pcm))
        .map_err(|e| format!("no pude escribir {}: {e}", path.display()))
}
