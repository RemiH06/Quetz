# Quetz: especificación v0 (borrador)

Quetz es un lenguaje para escribir música como código. Un proyecto es un manifiesto (`quetz.toml`) con los instrumentos, sus colores y sus formas, más uno o varios archivos `.qtz` con la música. No necesita audio grabado: todo instrumento puede sintetizarse a partir de una función matemática. Si se quiere, un instrumento puede usar un sample.

Estado: borrador de diseño. No hay intérprete todavía.

## 1. Principios

1. **El programa se evalúa a una partitura.** Ejecutar un `.qtz` produce una línea de tiempo de eventos (nota, inicio, duración, intensidad, instrumento, color, forma). Un motor separado la convierte en sonido o en imagen. El lenguaje es Turing-completo, pero su resultado siempre es una partitura finita y determinista.
2. **El color es la identidad del instrumento.** Cada instrumento tiene un color hexadecimal único en el proyecto. Ese mismo color pinta el código, las figuras, el fondo del editor y las pistas.
3. **Lo que suena es lo que se ve.** La función matemática que define el timbre de un instrumento es también la figura que lo representa.
4. **Todo es nombre + argumentos.** Notas, silencios, acordes y controles de tiempo se escriben como llamadas: `do4(1000)`, `every(1000, 10s) { ... }`.
5. **Destino de la transcripción.** La sintaxis debe ser lo bastante regular y compacta para que una canción transcrita automáticamente se emita como Quetz legible.
6. **Completo por composición, no por palabras clave.** Cada capacidad nueva entra como función u operación de patrón con la forma de siempre (`nombre(args)`, `a.op(...)`), no como sintaxis especial. Si una pieza se puede leer sin conocer el lenguaje, va bien; si una función nueva obliga a explicar una regla aparte, se rediseña.

## 2. Proyecto y manifiesto

Un proyecto es una carpeta con `quetz.toml` en la raíz. El manifiesto se carga solo; no se importa desde el código.

```toml
[project]
name = "demo"
bpm = 120                         # opcional; habilita la unidad b (beat)

[instruments.guitar]
color = "#E4572E"                 # obligatorio y único en el proyecto
wave  = "sin(x) + 0.4*sin(2*x)"   # timbre: un periodo en x ∈ [0, tau)
env   = { a = 5, d = 120, s = 0.6, r = 300 }   # envolvente ADSR en ms (s es nivel 0 a 1); opcional, por omisión { a = 5, d = 0, s = 1, r = 50 }

[instruments.metal_drum]
color  = "#2E86AB"
sample = "samples/kick.wav"       # alternativa a wave
```

Reglas:
- `color` se repite → error de compilación que nombra ambos instrumentos.
- Un instrumento tiene `wave` o `sample`, no los dos.
- `sample` es un WAV PCM (entero de 8 a 32 bits o float de 32, mono o estéreo) con ruta relativa a `quetz.toml`. `root` (opcional, `do4` por omisión) es la nota en la que suena sin transponer; las demás notas lo remuestrean, así que una octava arriba dura la mitad. Solo se carga si el instrumento suena.
- Las fórmulas de `wave` usan las mismas funciones matemáticas que el lenguaje (§8).
- Los nombres de instrumento son identificadores: letras, dígitos y `_`, sin empezar con dígito.

## 3. Léxico

- Comentarios: `// hasta el fin de línea`.
- Los saltos de línea y espacios no tienen significado: `do(500) re(300)` en una línea es lo mismo que en dos. `;` es separador opcional.
- Números: `500`, `0.6`, `1/8` (fracción, solo como duración). La fracción va pegada: `1/8` es un octavo de compás y `1 / 8`, con espacios, es una división.
- Extensión de archivo: `.qtz`.

## 4. Notas

Solfeo de do fijo: `do re mi fa sol la si`.

| Forma | Significado |
|---|---|
| `do` | do de la octava 4 |
| `do5` | octava explícita (0 a 9) |
| `do#`, `do#5` | sostenido |
| `sib`, `sib3` | bemol |
| `_` | silencio |

Una nota sin duración es un valor de altura; con paréntesis es un evento:

```qtz
do4(1000)               // do, 1000 ms
do4(1000, vel: 0.6)     // intensidad de 0 a 1 (default 0.8)
_(1500)                 // silencio de 1500 ms
[do mi sol](2000)       // acorde: las tres a la vez, 2000 ms
nota(61, 500)           // altura calculada, en número MIDI (61 = do#4)
```

## 5. Duraciones y unidades

La unidad base es el milisegundo. Un número sin unidad son ms.

| Escritura | Valor |
|---|---|
| `500`, `500ms` | 500 ms |
| `10s` | 10 000 ms |
| `1b` | un beat, `60000 / bpm` ms (requiere `bpm`) |
| `1/8` | un octavo de compás de 4 beats (requiere `bpm`) |

Todo se normaliza a ms al evaluar.

## 6. Partes y capas

Una `part` es una función que devuelve un patrón. Sus instrucciones se encadenan en secuencia: cada evento empieza cuando termina el anterior.

```qtz
@guitar
part riff {
  do4(1000)
  _(1500)
  re4(500)
}

part subida(n) {            // con parámetros
  for (i in 0..n) { do(200).up(i) }
}
```

**Decorador.** `@instrumento` asigna el instrumento a la parte que le sigue. El editor pinta el decorador y la parte con el color del manifiesto. Una parte sin decorador hereda el instrumento de quien la toca. Si se toca sin instrumento (por ejemplo, directo en `play`), es error.

**Capas.** Varias partes con el mismo nombre y distinto instrumento son capas de una misma sección. El `@` que elige una capa va pegado al nombre (`riff@piano`); con espacio antes es un decorador:

```qtz
@guitar part riff { ... }
@piano  part riff { ... }

riff          // las dos capas a la vez
riff@piano    // solo la capa del piano
```

Dos partes con el mismo nombre y el mismo instrumento son error. Una sección con capas dura lo que su capa más larga.

**Azúcar `sing`.** `sing(espera, dur).nota` equivale a `_(espera) nota(dur)`, y `sing(dur).nota` a `nota(dur)`. Se conserva por legibilidad; la forma canónica es la de §4.

## 7. Álgebra de patrones

| Operación | Significado |
|---|---|
| `a >> b` | secuencia: `b` empieza cuando termina `a` |
| `a & b` | simultáneo: ambos empiezan a la vez |
| `a * 4` | repetir en secuencia |
| `a.up(3)` | transponer 3 semitonos (negativo baja) |
| `a.speed(2)` | doble de rápido (las duraciones se dividen entre 2) |
| `a.at(4000)` | desplazar el inicio 4000 ms |
| `a.vel(0.5)` | escalar la intensidad (el resultado se topa en 1) |

Precedencia, de menor a mayor: `>>`, `&`, `+ -`, `* / %`, `-` unario y los sufijos (`.up(...)`, `@capa`). `a & b >> c` es `(a & b) >> c` y `riff * 4 >> b` es `(riff * 4) >> b`. `a.at(t)` deja un silencio de `t` al inicio, así que el patrón dura `t` más.

Controles de tiempo:

```qtz
repeat(4) { do(250) mi(250) }          // 4 veces en secuencia
every(1000, 10s) { do(500) re(300) }   // un ciclo cada 1000 ms durante 10 s
```

En `every`, cada ciclo empieza a tiempo aunque el anterior no haya terminado (se enciman). Si el cuerpo dura menos que el periodo, el resto es silencio. El bloque ocupa exactamente su duración total (`10s`): lo que sigue empieza ahí, y las notas que se pasan se enciman sin cortarse.

## 8. Valores, control y matemáticas

```qtz
val base = 500              // inmutable
var n = 3                   // mutable
val motivo = la(5000)       // un patrón también es un valor
motivo                      // y se toca al escribirlo como instrucción

if (n > 2) { do(base) } else { re(base) }
for (i in 0..n) { ... }
fn doble(x) { return x * 2 } // función que no produce eventos
```

Tipos: número, booleano, texto, altura, patrón, lista. Recursión permitida.

Reglas:

- **Ámbito.** En el nivel superior solo van `val`, que se evalúan antes que los `play`. Una parte o `fn` ve sus parámetros y los `val` globales, no las variables de quien la llama. El cuerpo de `repeat` y `every` ve las variables de alrededor, pero no las reasigna: se evalúa una vez y se repite.
- **`fn` no toca notas.** Devuelve un valor con `return`, que puede ser un patrón (`return do(100) >> mi(100)`). Una expresión suelta dentro de una `fn` es error, y terminar sin `return` también.
- **Alturas y listas.** `do4` sin paréntesis es una altura. `do4 + 7` transpone, `mi - do` da 4. Una altura se toca con duración (`p(500)`) y una lista de alturas es un acorde (`[do mi sol](2000)`, `escala(500)`). `xs[i]` indexa, `len(xs)` mide, `a + b` concatena listas y textos, y `0..n` es la lista de 0 a n - 1.
- **Pegado.** `(` y `[` pegados a lo anterior llaman o indexan; con espacio empiezan una sentencia nueva: `riff (a >> b)` son dos sentencias.
- **Instrumento al tocar.** Una nota recibe su instrumento de la parte decorada que la toca, así que `val motivo = la(5000)` puede vivir en el nivel superior.
- **Límites.** 10 millones de pasos, 256 llamadas anidadas, 1 millón de eventos, listas de 1 millón y 1 hora de partitura. Al pasarse, el error dice cuál.

Funciones matemáticas integradas (las mismas en `.qtz` y en el manifiesto):

- Trigonométricas: `sin cos tan asin acos atan atan2`, hiperbólicas `sinh cosh tanh`
- Exponenciales: `exp ln log10 log(x, base) sqrt pow`
- Redondeo y signo: `abs sign floor ceil round fract mod`
- Rango: `min max clamp lerp`
- Constantes: `pi tau e`
- Azar determinista: `rand(x)` y `noise(x)` dan números en [0, 1). `rand(3)` siempre da lo mismo; `noise` es suave entre enteros. La semilla global (`quetz render ... --seed N`, 0 por omisión) cambia todos los valores a la vez: la misma fuente con la misma semilla da la misma canción en cualquier máquina. En las fórmulas del manifiesto la semilla siempre es 0, así que el timbre no cambia con `--seed`.

## 9. Módulos

```qtz
import samples as samp      // carga samples.qtz; la extensión es opcional

@metal_drum
part riff = samp.riff@bass  // ritmo y alturas de samples.qtz, timbre de metal_drum
```

Al tomar una capa de otro módulo se conservan sus tiempos; solo cambia el instrumento. Para alterar los tiempos se usa el álgebra (`.speed`, `.at`).

Reglas:

- `import nombre` busca `nombre.qtz` en la carpeta del archivo que importa. Sin `as`, el alias es el nombre.
- `alias.parte`, `alias.parte(args)`, `alias.parte@capa`, `alias.funcion(args)` y `alias.val` dan acceso a lo que define el módulo.
- Los `play` de un módulo importado no suenan; solo los del archivo principal.
- Un `import` circular es error y el mensaje muestra la cadena completa. Un módulo importado por dos archivos se carga una sola vez.
- `part x = expr` necesita decorador, y ese instrumento reemplaza el de todo lo que suena dentro, aunque ya tuviera uno. Una parte normal solo llena el instrumento que falta.

## 10. Canción

`play` define lo que suena. Puede haber varios `play`; se tocan en secuencia. Solo suena lo que está en `play`: una expresión suelta en el nivel superior no suena, así un módulo importado nunca toca nada por su cuenta.

```qtz
play riff * 4 >> subida(8)
```

## 11. Decisiones abiertas

- Eventos solo visuales (por ejemplo `flash(200)`, un destello del color del instrumento sin sonido) para coreografiar el fondo del editor.
- Efectos (reverb, delay, eco) como parte del instrumento en el manifiesto, como operación de patrón (`a.reverb(...)`) o ambos.
- Formas que no son el timbre (por ejemplo curvas polares `r = 1 + 0.3*cos(5*t)`) como campo `shape` opcional.
- Microtonos y afinaciones no temperadas.
- Tempo variable dentro de una canción.

## 12. Proyectos similares

Revisión hecha el 2026-11-27, de memoria; falta verificar estado actual de cada uno.

| Idea | Prior art |
|---|---|
| Tiempo en ms como unidad central | ChucK (`500::ms => now;`), Csound, SuperCollider |
| Ligero, en Rust, también en el navegador | Glicol |
| Patrones con transposición y ritmos reusables | TidalCycles, Strudel |
| Notación de notas en texto plano | Alda, ABC, LilyPond |
| Audio y visuales desde el mismo código | Gibber, Hydra, Punctual, Sonic Pi |
| Forma matemática como timbre | síntesis por wavetable y aditiva; oscilloscope music |

Lo que Quetz propone y no está junto en ninguno: el color único como identidad de cada instrumento en todo el sistema, una misma función como timbre y figura, capas por nombre, y ser el formato de salida de una transcripción automática de canciones (en QuetzBeats).

### 12.1 Por qué usar Quetz

Como lenguaje de audio de propósito general, Quetz no gana. La [lista de lenguajes de audio](https://en.wikipedia.org/wiki/List_of_audio_programming_languages) se divide en tres familias y en cada una hay alguien mejor:

| Familia | Referentes | En qué le ganan a Quetz |
|---|---|---|
| Síntesis y DSP | Csound, SuperCollider, ChucK, Faust, Pd/Max | Décadas de unidades de audio, rendimiento y comunidad |
| Patrones y live coding | TidalCycles, Strudel, Sonic Pi, Gibber | Notación de patrones muy compacta, se toca en vivo |
| Notación | LilyPond, Alda, ABC, MML | Partitura impresa, formatos ya establecidos |

Quetz vale en el hueco que ninguno cubre bien: ser el **formato de partitura legible, determinista y con imagen** que QuetzBeats produce y consume.

1. **La salida es una partitura como datos, no audio.** Eventos con color y forma, exportables a JSON. MIDI y MusicXML no definen el timbre; Strudel tiene visuales, pero dependen de su runtime de JS. En Quetz la función es timbre y figura, así que los visuales salen de la misma fuente.
2. **Destino de la transcripción canción → Quetz.** Pide sintaxis regular, sin ambigüedad y lineal en el tiempo. La mininotación de Tidal es cíclica: va bien para loops, mal para una canción con forma A-B-puente. Alda es lineal, pero no tiene timbre ni color.
3. **Determinismo entre nativo y WASM.** Misma fuente y semilla, mismos samples. SuperCollider y Csound no lo garantizan bit a bit entre máquinas.
4. **Se incrusta como crate de Rust.** El DAW, la extensión y el navegador usan el mismo núcleo.
5. **Solfeo de do fijo** (`do#5`, `sib3`): natural para quien aprendió música en español, y casi ningún lenguaje de la lista lo trae.

**Competidor real: Glicol** (Rust, WASM, sintaxis compacta). La línea que separa a Quetz es que Glicol es un grafo de audio en vivo y Quetz una partitura finita con identidad visual. Si los puntos 1 y 2 se diluyen, Quetz sobra.

**Riesgo:** el valor depende de QuetzBeats. Sin transcripción ni visuales, Quetz queda como ejercicio de intérprete en Rust: útil para aprender, insuficiente para que alguien más lo adopte.

### 12.2 Prueba de valor

Escribir la misma pieza (por ejemplo `examples/lenguaje.qtz`) en Quetz, Strudel, Alda y Glicol, y comparar:

| Criterio | Cómo se mide |
|---|---|
| Compacto | Líneas y caracteres frente a las otras tres versiones |
| Legible | Alguien que no conoce Quetz explica qué suena, sin ayuda |
| Determinista | Misma partitura JSON y mismo WAV (hash) en Windows, Linux y WASM |
| Con imagen | La partitura trae color y forma por evento sin código extra |

Si Quetz pierde en compacto y legible, se ajusta la sintaxis antes de agregar funciones. Repetir la prueba al cerrar cada versión.
