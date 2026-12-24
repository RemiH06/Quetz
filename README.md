![Built with Love](https://raw.githubusercontent.com/RemiH06/ReadMyWidgets/main/badges/built-with-love.svg)
![Uses Git](https://raw.githubusercontent.com/RemiH06/ReadMyWidgets/main/badges/uses-git.svg)
![Made with Rust](https://raw.githubusercontent.com/RemiH06/ReadMyWidgets/main/badges/made-with-rust.svg)

```ascii
 ██████╗ ██╗   ██╗███████╗████████╗███████╗
██╔═══██╗██║   ██║██╔════╝╚══██╔══╝╚══███╔╝
██║   ██║██║   ██║█████╗     ██║     ███╔╝
██║▄▄ ██║██║   ██║██╔══╝     ██║    ███╔╝
╚██████╔╝╚██████╔╝███████╗   ██║   ███████╗
 ╚══▀▀═╝  ╚═════╝ ╚══════╝   ╚═╝   ╚══════╝

   Lenguaje de programación musical      by RemLam (@RemiH06)      version 0.1.0
```

![License](https://img.shields.io/badge/License-AGPL%20v3-blue.svg?style=for-the-badge)

---

## Descripción general

**Quetz** es un lenguaje para escribir música como código. Un proyecto es un manifiesto `quetz.toml` con los instrumentos y archivos `.qtz` con la música. Cada instrumento tiene un color hexadecimal único, que es su identidad en todo el sistema, y una función matemática que es a la vez su timbre y su figura: no hace falta audio grabado, aunque también acepta samples WAV.

El programa no se interpreta ni se compila en el sentido clásico: se **evalúa a una partitura**, una línea de tiempo finita de eventos con altura, duración, intensidad, instrumento y color. Un motor aparte la convierte en sonido o en imagen. El lenguaje es Turing-completo, pero su resultado siempre es finito y **determinista**: la misma fuente con la misma semilla da el mismo WAV, byte a byte, en Windows y en Linux.

```qtz
import samples as samp

@guitar
part riff {
  do4(1b) _(1/4) re4(1/8) mi4(3b)
}

@piano
part riff {
  every(1000, 4s) { do(500) re(300, vel: 0.5) }
  [do mi sol](2000, vel: 0.6)
}

@metal_drum
part riff = samp.riff@bass        // ritmo del bajo de samples.qtz, timbre del bombo

@guitar
part subida(n) {
  for (i in 0..n) { do(200 + 50 * sin(i)).up(i) }
}

play riff * 4 >> subida(8)
```

La especificación completa está en [`docs/diseno.md`](docs/diseno.md); los requisitos de esta versión, en [`docs/srs-v0.md`](docs/srs-v0.md), y las decisiones de stack y las reglas de determinismo, en [`docs/stack.md`](docs/stack.md).

```diff
- v0 renderiza a WAV mono de 48 kHz; todavía no hay reproducción en tiempo real ni estéreo.
- Las formas de onda con saltos (`sign`, `floor`) no están limitadas en banda: suenan ásperas en notas agudas.
- El núcleo está listo para WASM, pero ese build todavía no existe ni se ha probado.
```

## Instalación

1. Instala Rust 1.88 o posterior (edición 2024), por ejemplo con [rustup](https://rustup.rs).
2. Clona el repositorio y compila en modo release:

   ```bash
   git clone https://github.com/RemiH06/Quetz.git
   cd Quetz
   cargo build --release
   ```

3. El ejecutable queda en `target/release/quetz` (`quetz.exe` en Windows). Prueba con los ejemplos:

   ```bash
   ./target/release/quetz render examples/demo.qtz -o demo.wav
   ```

4. Para correr las pruebas:

   ```bash
   cargo test
   ```

## Argumentos de ejecución

`quetz` busca `quetz.toml` en la carpeta del archivo y en las superiores.

- `quetz check <archivo.qtz>` valida el proyecto sin renderizar. Sale con código distinto de 0 si hay errores, así que sirve para CI.
- `quetz score <archivo.qtz> [-o salida.json]` emite la partitura en JSON (versión 0 del formato), en pantalla o en un archivo.
- `quetz render <archivo.qtz> -o salida.wav` renderiza a WAV mono de 16 bits, normalizado a -1 dBFS.
- `quetz lsp` es el servidor de lenguaje que usa la extensión de VS Code (`editors/vscode/`). Habla LSP por la entrada y salida estándar.
- `--seed N` (en `score` y `render`) cambia la semilla global de `rand` y `noise`. Por omisión es 0.

Los errores citan archivo, línea y columna:

```
examples/demo.qtz:21:6: error: la parte `subida` no tiene instrumento: agrega `@instrumento` antes de `part subida`
    part subida(n) {
         ^^^^^^
```

## Características

- Notas en solfeo de do fijo con alteración y octava como sufijo (`do#5`, `sib3`), silencios (`_(500)`), acordes (`[do mi sol](2000)`) y alturas MIDI (`nota(61, 500)`).
- Tiempo en milisegundos, con `s`, beats (`2b`) y fracciones de compás (`1/8`) cuando el manifiesto define `bpm`.
- Partes con parámetros y capas por nombre: varias `part riff` con distinto `@instrumento` suenan juntas, y `riff@piano` toma una sola.
- Álgebra de patrones: `>>` (secuencia), `&` (simultáneo), `* n`, `.up`, `.speed`, `.at` y `.vel`, más `repeat(n) { }` y `every(periodo, total) { }`.
- Lenguaje completo: `val`, `var`, `if`, `for`, `fn` con recursión, listas, textos y alturas como valores (`do + 7`).
- Matemáticas deterministas (trigonométricas, hiperbólicas, exponenciales, redondeo), iguales en el código y en las fórmulas de timbre, con `rand` y `noise` de semilla global.
- Módulos con `import`, acceso a partes, funciones y `val` de otro archivo, y detección de `import` circulares.
- Instrumentos por fórmula (`wave = "sin(x) + 0.4*sin(2*x)"`) con envolvente ADSR, o por sample WAV con nota raíz y transposición por remuestreo.
- Límites que garantizan una salida finita (pasos, anidación, eventos y una hora de partitura), con mensajes que dicen cuál se excedió.
- Extensión de VS Code (`editors/vscode/`) sobre `quetz lsp`: cada parte pintada con el color de su instrumento, errores en vivo y selector de color en `quetz.toml`.
- Núcleo (`quetz-core`) sin entrada ni salida de archivos: recibe un lector, así la CLI y una futura versión en el navegador usan el mismo código.

## Características futuras

- QuetzBeats: un DAW que usa Quetz como biblioteca, con QuetzBoard y la transcripción de canciones a Quetz.
- Build en WebAssembly con el mismo determinismo que el nativo.
- Eventos solo visuales, efectos, formas independientes del timbre, microtonos y tempo variable.

## Autoría

por RemLam ([@RemiH06](https://github.com/RemiH06))
