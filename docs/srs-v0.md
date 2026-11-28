# Quetz: requisitos del intérprete v0

Versión 0.1 · 2026-11-27 · Remi

Mini-SRS. La sintaxis y la semántica están en `docs/diseno.md`; aquí se fija qué entra en v0, cómo se verifica y en qué orden se construye.

## 1. Objetivo

Un CLI `quetz` que lee un proyecto (`quetz.toml` y archivos `.qtz`), lo evalúa a una partitura y la convierte en WAV, siempre con el mismo resultado.

**Para quién:** Remi, para escribir y escuchar música. Después lo usa QuetzBeats como biblioteca.

**Métrica de éxito:** `quetz render examples/demo.qtz -o demo.wav` suena como dice la especificación, y el SHA-256 del WAV es igual en dos corridas y entre Windows y Linux.

## 2. Restricciones (decisiones ya tomadas)

- Evaluar a partitura. El lenguaje es Turing-completo, pero la salida es finita y determinista.
- La sintaxis es la de `docs/diseno.md` v0. Todo va con paréntesis.
- El lenguaje se propone en Rust, sin Python ni JS/TS; la elección la confirma `stack-selection`.
- Toda dependencia pasa por `ponytail`.
- Decisiones del 2026-11-27 que cierran huecos de la especificación:
  - Una parte que se toca sin instrumento asignado (ni por decorador ni por herencia) produce un error.
  - `every(p, total)` ocupa exactamente `total` en la secuencia. Las notas que pasan de `total` se enciman con lo que sigue y no se cortan.
  - Solo suena lo que está en `play`. Las expresiones sueltas en el nivel superior no suenan.
  - La mezcla se normaliza al pico, a -1 dBFS.

## 3. Alcance

**Entra en v0**
- Manifiesto: `project` con `name` y `bpm`, e instrumentos con `color`, `wave`, `env` y `sample`.
- Todo `docs/diseno.md` §3 a §10: notas, unidades, partes y capas, álgebra de patrones, `repeat`, `every`, valores, control, funciones, matemáticas, `rand` y `noise`, módulos y `play`.
- Tres comandos: `quetz check`, `quetz score` (partitura en JSON) y `quetz render` (WAV).
- Errores con archivo, línea, columna y un mensaje en español.

**No entra en v0**
- Todo lo de §11 que sigue abierto: `flash`, efectos, `shape`, microtonos y tempo variable.
- Reproducción en tiempo real (`cpal`), WASM, editor, extensión y LSP.
- SF2 y SFZ, Karplus-Strong (`pluck`) y bandlimiting del `wave`.
- Formatos distintos de WAV (ni MP3 ni FLAC) y estéreo o paneo: v0 es mono.

## 4. Requisitos funcionales

| ID | El sistema debe... | Prioridad | Aceptación |
|---|---|---|---|
| RF-01 | Leer `quetz.toml` desde la carpeta del `.qtz` o de una superior, y validarlo. | Debe | Si dos instrumentos comparten color, el error nombra a los dos. Si un instrumento tiene `wave` y `sample`, o ninguno de los dos, también es error. |
| RF-02 | Tokenizar y parsear un `.qtz` a un AST con posiciones de origen. | Debe | Cada construcción de §3 a §10 tiene una prueba de parseo. Un error de sintaxis da `archivo:línea:col` y lo esperado. |
| RF-03 | Resolver notas: solfeo de do fijo, `#` y `b`, octava 0 a 9 (si se omite, 4), con `la4 = 440 Hz` en temperamento igual. | Debe | `do4` = MIDI 60, `do#5` = 73, `sib3` = 58, `la4` = 69. |
| RF-04 | Normalizar duraciones a ms: número sin unidad, `ms`, `s`, `b` y fracciones. | Debe | Con `bpm = 120`: `1b` = 500 ms y `1/8` = 250 ms. Usar `b` o una fracción sin `bpm` es error. |
| RF-05 | Eventos: nota, silencio, acorde, `vel:` (0 a 1, 0.8 por omisión) y `nota(midi, dur)`. | Debe | `[do mi sol](2000, vel: 0.6)` da tres eventos con el mismo inicio, 2000 ms y vel 0.6. |
| RF-06 | Partes con y sin parámetros, decorador `@instrumento`, herencia de instrumento y capas por nombre con selección `parte@inst`. | Debe | En el demo, `riff` da las capas de guitarra, piano y metal_drum, y `riff@piano` solo la del piano. Dos capas con el mismo nombre e instrumento, o una parte sin instrumento al tocarse, son error. |
| RF-07 | Álgebra: `>>`, `&`, `* n`, `.up`, `.speed`, `.at`, `.vel`. | Debe | Hay una prueba por operación sobre la lista de eventos. Una sección con capas dura lo que su capa más larga. |
| RF-08 | `repeat(n) { }` y `every(p, total) { }` con la semántica de §2. | Debe | `every(1000, 10s)` crea 10 ciclos, que empiezan en 0, 1000, ..., 9000, y ocupa 10 000 ms. |
| RF-09 | `val`, `var`, `if`, `for`, `fn` con `return` y recursión, y los tipos número, booleano, texto, altura, patrón y lista. | Debe | Un `fn` recursivo de Fibonacci da el valor esperado. Reasignar un `val` es error. |
| RF-10 | Las funciones matemáticas de §8, las mismas en `.qtz` y en `wave`. | Debe | Hay una tabla de pruebas con un valor por función. `rand(s)` y `noise(x)` dan valores fijos documentados. |
| RF-11 | `import mod as alias`, acceso `alias.parte@inst` y reasignación de instrumento conservando tiempos. | Debe | `samp.riff@bass` tocado con `@metal_drum` da los tiempos de `samples.qtz` con el instrumento `metal_drum`. Un import circular es error. |
| RF-12 | `play`: varios `play` se tocan en secuencia y forman la canción. | Debe | El demo produce una partitura que no está vacía. Un archivo sin `play` da una partitura vacía y un aviso. |
| RF-13 | `quetz score` emite la partitura en JSON: eventos ordenados por inicio, con `start_ms`, `dur_ms`, `midi`, `vel`, `instrument` y `color`, más los instrumentos con su `wave` o `sample`. | Debe | Hay una prueba de snapshot del JSON del demo. |
| RF-14 | Sintetizar `wave`: se compila la fórmula y se muestrea un periodo en una tabla, se aplica la envolvente ADSR de `env` y la frecuencia de la nota. | Debe | Un `sin(x)` en `la4` produce 440 Hz, comprobado al contar los cruces por cero. |
| RF-15 | Tocar un `sample` WAV PCM. La nota raíz es `do4` y la altura se transpone con remuestreo lineal. | Debería | `do5` dura la mitad que `do4` con el mismo sample. |
| RF-16 | `quetz render`: mezcla mono a 48 kHz, normalizada al pico a -1 dBFS, en WAV PCM de 16 bits. | Debe | El pico del archivo es -1 dBFS ± 0.01 dB. |
| RF-17 | `quetz check`: valida sin renderizar y sale con código distinto de 0 si hay errores. | Debe | Sirve para CI y para el editor. |

## 5. Requisitos no funcionales

| ID | Categoría | Requisito | Cómo se verifica |
|---|---|---|---|
| RNF-01 | Determinismo | La misma fuente da un JSON y un WAV idénticos byte a byte en Windows y Linux. Nada depende del reloj, de un azar del sistema, del orden de iteración de un `HashMap` ni de la `libm` de la plataforma. | Prueba de hash en Windows (Aerilate) y en Linux (WSL o Bakery). |
| RNF-02 | Terminación | Hay límites configurables: 10⁷ pasos de evaluación, 10⁶ eventos y 1 h de partitura. Al pasarlos sale un error que dice cuál límite se excedió. | `fn f() { return f() }` y `repeat(1e9)` fallan con ese mensaje. |
| RNF-03 | Rendimiento | En Aerilate, el demo se renderiza en menos de 2 s y 3 min de música en menos de 10 s. | Benchmark en la CLI. |
| RNF-04 | Errores | Todo error de usuario sale como diagnóstico y nunca como pánico. | Ninguna prueba con entrada inválida termina en pánico. Si el tiempo alcanza, se agrega fuzzing ligero del parser. |
| RNF-05 | Arquitectura | El núcleo (parser, evaluador y partitura) es una biblioteca sin E/S de archivos ni de audio, que la CLI envuelve. | El núcleo compila sin `std::fs`, para que QuetzBeats lo use como crate o en WASM. |
| RNF-06 | Mantenibilidad | Las pruebas corren con un solo comando y cubren cada RF. | `cargo test` pasa en verde. |

## 6. Interfaces

- **Entrada:** `quetz.toml` y archivos `.qtz` en UTF-8.
- **Partitura:** el JSON de RF-13. Es el contrato con QuetzBeats y lleva el campo `"version": 0`.
- **Salida de audio:** WAV de RF-16.
- **CLI:**
  - `quetz check <archivo.qtz>`
  - `quetz score <archivo.qtz> [-o archivo.json]`
  - `quetz render <archivo.qtz> -o archivo.wav [--seed N]`

## 7. Riesgos

| Riesgo | Disparador | Impacto | Respuesta |
|---|---|---|---|
| `sin`, `exp` y `ln` dan bits distintos según la plataforma. | El hash de Windows y el de Linux difieren. | Rompe RNF-01. | Usar una `libm` en Rust puro para toda la matemática, nunca la del sistema. Probar el hash entre plataformas desde la iteración 1. |
| Aliasing en `wave` con saltos (`sign`, `floor`). | Una onda cuadrada suena áspera en notas agudas. | Calidad, no corrección. | Se acepta en v0; el bandlimiting queda para v1. |
| La gramática es ambigua (`do(500)` como nota contra llamada, `riff@piano` contra decorador). | Conflictos al escribir el parser. | Retrabajo. | Parser descendente recursivo escrito a mano, con la tabla de precedencias fijada en la iteración 1. |
| Se cuela §11 en el alcance. | Pedir efectos o `flash` "rápido". | Se retrasa v0. | Se anota en §9 de este documento y entra en v0.1. |
| Semántica de capas con duraciones distintas en `* n` y `>>`. | Resultados que no se esperaban en el demo. | Confusión. | La regla de RF-07 (manda la capa más larga) queda documentada en `diseno.md`. |

## 8. Iteraciones

Cada iteración funciona de punta a punta, del archivo al WAV.

| # | Meta | Incluye | Cierre | Sesiones |
|---|---|---|---|---|
| 1 | MVP: una melodía suena y suena igual en todas partes. | RF-01, 02 y 03 (solo notas y silencios), 04 (solo ms), 06 (una parte con `@`), 12, 14, 16, RNF-01 y 05 | `do4(500) re4(500) mi4(1000)` da un WAV que suena correcto, con el mismo hash en Windows y Linux. | 2 a 3 |
| 2 | Patrones y tiempo. | RF-04 completo, 05, 06 (capas), 07, 08, 13 | Un demo sin `import` ni `fn` da el JSON esperado, verificado con snapshot. | 3 a 4 |
| 3 | El lenguaje completo. | RF-09, 10, RNF-02 y 04 | `subida(8)` con `sin(i)` y una recursión con límite funcionan. Las entradas inválidas dan diagnósticos. | 3 a 4 |
| 4 | Proyecto completo. | RF-11, 15, 17, RNF-03 y 06 | `examples/demo.qtz` completo, con import y sample, renderiza. Pasa el criterio de éxito de §1. | 2 a 3 |

Total estimado: de 10 a 14 sesiones. El supuesto que más puede alargarlo es el determinismo entre plataformas (riesgo 1).

**Mecanismo central, para `stack-selection`:** un evaluador de árbol, escrito a mano, que produce una partitura y un DSP de punto flotante, con salida idéntica byte a byte en nativo (Windows y Linux) y en WASM.

## 9. Preguntas abiertas

- La forma en JSON de `wave` para QuetzBeats: ¿la fórmula como texto, la tabla muestreada o las dos? Responsable: Remi, cuando arranque QuetzBeats.
- El resto de §11 de `diseno.md` (`flash`, efectos, `shape`, microtonos, tempo variable) queda para después de v0. Responsable: Remi.

## 10. Registro de cambios

- 2026-11-27: iteración 4 cerrada y v0 completo. `import` con alias, miembros de módulo y ciclos detectados; `part x = expr` reasigna instrumento; samples WAV con `root` y remuestreo lineal, cargados solo si suenan; `compile_project` con un lector que pasa quien llama. `examples/demo.qtz` renderiza completo (160 eventos, 49.6 s) con el mismo SHA-256 en Windows y Linux (`794bf032…`). RNF-03: demo en 0.48 s y 3 min de música en 2.4 s (release, Aerilate). El bombo del ejemplo se genera con Quetz (`examples/samples/kick.qtz`).
- 2026-11-27: iteración 3 cerrada. `val`, `var`, `if`/`else if`, `for`, `fn` con `return` y recursión, listas, textos, alturas como valor, `rand` y `noise` con `--seed`. Límites de RNF-02 con mensajes; fuzzing ligero sin pánicos (400 mutaciones por corrida, 6000 en una corrida larga). Las notas reciben su instrumento al tocarse (no al crearse). Snapshots de `patrones.qtz` y `lenguaje.qtz` (semilla 7) idénticos en Windows y Linux. `rand(0, 1.0)` de referencia: 0.013996059553765816.
- 2026-11-27: iteración 2 cerrada. Acordes, `nota()`, `sing`, unidades `b` y fracciones, álgebra completa, `repeat`, `every`, partes con parámetros, selección de capa y `quetz score` con snapshot (`examples/patrones.qtz`, 45 eventos). Reglas de sintaxis nuevas en `diseno.md`: fracción pegada, `@capa` pegado, precedencia de `>>` y `&`. Tope de 64 partes anidadas y 10⁶ eventos (adelanto de RNF-02); la CLI evalúa en un hilo con 64 MB de pila.
- 2026-11-27: iteración 1 cerrada. `melodia.qtz` da el mismo WAV en Windows y Linux (SHA-256 `8f6d1f76…`). Se adelantaron piezas baratas: capas, herencia de instrumento, `vel:`, unidad `s` y toda la matemática de §8 salvo `rand` y `noise`. Por decisión de implementación, `env` es opcional con valor por omisión `{ a = 5, d = 0, s = 1, r = 50 }`.
- 2026-11-27: versión inicial. Se fijan la parte sin instrumento como error, `every` con duración exacta, `play` obligatorio y la normalización al pico.
