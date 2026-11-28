# Quetz: stack del intérprete v0

2026-11-27 · Sale de `stack-selection` sobre el mecanismo central de `docs/srs-v0.md` §8.

## Mecanismo central

Un evaluador de árbol escrito a mano. Produce una partitura y la convierte en audio con DSP de punto flotante. El resultado tiene que ser idéntico byte a byte en Windows, en Linux y en WASM.

## Lenguaje: Rust

| Candidato | Contra el mecanismo |
|---|---|
| **Rust** | WASM es un target de primera clase. `f64` es IEEE 754 y el compilador no fusiona `a*b+c` en FMA por su cuenta. Los enums con `match` sirven bien para el AST. Ya se usa en Ariadne, que también parsea, y sale como un solo binario. |
| OCaml o Haskell | Son muy buenos para escribir intérpretes, pero su soporte de WASM y de audio es inmaduro, y QuetzBeats necesita el núcleo en WASM. |
| C++ o Zig | Cumplen, pero en C++ el determinismo de punto flotante depende de los flags del compilador (`-ffast-math`, contracción a FMA), y Zig todavía no tiene versión 1.0. |

Hay un solo lenguaje para el núcleo, la CLI y el futuro WASM. En el navegador solo va el pegamento mínimo de JS (decisión de Remi). Julia quedó descartada para el núcleo: no compila a WASM de forma práctica, arranca lento para una CLI y QuetzBeats no la puede incrustar.

## Otros lenguajes, fuera del núcleo

Regla (Remi, 2026-11-27): Rust para todo lo que corre en `quetz-core`, en la CLI o en el navegador. Las piezas que corren aparte (investigación o procesos offline en Pixilate) usan el lenguaje que mejor encaje. Se comunican solo por archivos: texto `.qtz`, partitura JSON (`"version": 0`) y WAV. Nunca por FFI. Cada lenguaje entra cuando llega su pieza, no antes.

| Pieza | Lenguaje | Cuándo |
|---|---|---|
| Semántica de referencia del álgebra de patrones (§7), con pruebas diferenciales contra Rust y programas al azar generados con QuickCheck | Haskell (opcional) | En paralelo a la iteración 2 |
| Laboratorio de síntesis realista (Karplus-Strong, guía de onda, cuerpo por convolución). Lo que funcione se porta a Rust. | Julia (Pluto) | Después de v0 |
| Análisis de audio sin ML para la transcripción (cromagrama, onsets, separar armónicos de percusión) | Julia | Con la transcripción de QuetzBeats |
| Compresor partitura → Quetz idiomático (detectar repeticiones y factorizarlas en `part`, `repeat`, `every`, `.up`) | Haskell | Con la transcripción de QuetzBeats |
| Inferencia de modelos de transcripción exportados a ONNX | Rust (`ort` o `tract`) | Con la transcripción de QuetzBeats |

## Estructura

Un workspace de Cargo con dos crates:

- **`quetz-core`**: léxico, parser, evaluador, partitura y síntesis a un buffer de muestras. No hace E/S (RNF-05).
  - Recibe el texto de `quetz.toml` y de los `.qtz` como `&str`.
  - Los `import` se resuelven con un cargador que pasa quien llama (`Fn(&str) -> Result<String, _>`). Así, el mismo núcleo lee del disco en la CLI y de la memoria en el navegador.
- **`quetz-cli`**: el binario `quetz`. Lee archivos, parsea los argumentos y escribe el JSON y el WAV.

## Dependencias (filtradas con `ponytail`)

| Necesidad | Decisión | Por qué |
|---|---|---|
| Matemáticas deterministas | **`libm`** (MIT/Apache, port de musl en Rust puro) | `f64::sin` llama a la `libm` del sistema, que no es igual en MSVC, glibc y WASM. Toda la matemática pasa por `libm`, incluido `powf` y nunca `f64::powf`. Una prueba de lint con `grep` vigila que no se cuele `f64::sin` ni sus parientes. |
| Manifiesto TOML | **`toml` + `serde`** | Escribir un parser de TOML a mano no aporta nada. |
| JSON de la partitura | **`serde_json`** | Usa structs, con el orden de campos fijo, y `ryu` para los floats, que da la misma salida en toda plataforma. |
| WAV (escribir y leer samples) | **`hound`** (Apache-2.0, Rust puro y sin dependencias), en `quetz-core` | Escribir sería un encabezado de 44 bytes, pero leer samples reales tiene variantes de chunk. Una sola dependencia cubre las dos cosas. Vive en el núcleo porque trabaja sobre bytes en memoria: así WASM también decodifica samples. Los archivos los lee quien llama, con `Project::read`. |
| `rand(semilla)` y `noise(x)` | **Implementación propia**: SplitMix64 y value noise con hash fijo | El stream de `rand` puede cambiar entre versiones del crate y eso rompería las canciones ya escritas. Son unas 20 líneas. |
| Léxico y parser | **A mano**, descendente recursivo con precedencia (Pratt) | Da control total de los diagnósticos en español y evita generadores como pest o lalrpop y combinadores como chumsky. |
| Diagnósticos | **A mano**: `archivo:línea:col`, la línea de código y `^` debajo | Son unas 30 líneas. `codespan-reporting` solo si se queda corto. |
| CLI | **`std::env::args`** | Son tres subcomandos y dos flags. Si crece, se pasa a `lexopt`, no a `clap`. |
| Mapas | **`BTreeMap` y `Vec` de `std`** | El orden de iteración de `HashMap` es aleatorio y rompería el determinismo. |
| Pruebas | **`cargo test`** y **`sha2`** solo como dev-dependency | El hash esperado del WAV se guarda en la prueba. Los snapshots se comparan contra archivos JSON del repo, sin `insta`. |

Fuera de v0: `cpal` (tiempo real), `wasm-bindgen` y `fundsp`.

## Determinismo: reglas de código

1. Nada de `f64::{sin, cos, exp, ln, powf, ...}`. Todo va por `libm`. `+ - * /` y `sqrt` sí se permiten, porque IEEE 754 los exige redondeados exactamente igual en todas partes.
2. Nada de `HashMap` ni `HashSet` en nada que afecte la salida.
3. La conversión a PCM es explícita: se limita al rango, se escala, se redondea con `libm::round` y se hace el cast. Un `NaN` se vuelve 0 por regla, no por accidente.
4. La mezcla suma las voces en orden de evento (inicio, luego orden de aparición). La suma de floats no es asociativa, así que el orden también es parte del contrato.
5. El hash se verifica en Windows (MSVC) y en Debian (WSL) desde la iteración 1. WASM (`wasm32-wasip1`) se agrega cuando haya un runtime para correrlo.

### Verificar en Linux sin instalar Rust en WSL

Se compila desde Windows al target `x86_64-unknown-linux-musl`, enlazando con `rust-lld`, y los binarios estáticos se corren en Debian:

```sh
rustup target add x86_64-unknown-linux-musl
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
cargo build --release --target x86_64-unknown-linux-musl
cargo test --no-run --target x86_64-unknown-linux-musl
wsl -d Debian -- ./target/x86_64-unknown-linux-musl/release/quetz render examples/melodia.qtz -o /tmp/m.wav
wsl -d Debian -- sha256sum /tmp/m.wav   # debe coincidir con el de Windows
wsl -d Debian -- ./target/x86_64-unknown-linux-musl/debug/deps/quetz_core-<hash>
```

Se corre con `--skip sin_matematicas`: ese lint lee `src/` desde la ruta de Windows fijada al compilar. Las que cuentan son `melodia_determinista` y los snapshots de partitura, que van incrustados en el binario.

## Herramientas disponibles (verificado el 2026-11-27)

- Rust 1.98.1 con los targets `x86_64-pc-windows-msvc`, `wasm32-unknown-unknown` y `wasm32-wasip1`.
- WSL con Debian para la prueba de Linux.
