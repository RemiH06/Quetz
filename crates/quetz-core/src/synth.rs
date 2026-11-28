//! Partitura → muestras PCM. Determinista: solo `+ - * /` y `libm`, y las voces se suman en orden de evento.
//! También codifica y decodifica WAV en memoria, para que el núcleo siga sin E/S.

use std::io::Cursor;

use crate::eval::Score;
use crate::manifest::{Env, Manifest, SampleData, TABLE_SIZE, Timbre};

pub const SAMPLE_RATE: u32 = 48_000;
/// Pico de la mezcla normalizada, en dBFS (RF-16).
pub const PEAK_DBFS: f64 = -1.0;
/// Tope de un sample: 10 minutos a 48 kHz. Más que eso no es un sample.
const MAX_SAMPLE_FRAMES: usize = 10 * 60 * 48_000;

fn ms_to_samples(ms: f64) -> usize {
    libm::round(ms * f64::from(SAMPLE_RATE) / 1000.0) as usize
}

/// Envolvente ADSR lineal ya convertida a muestras; se calcula una vez por nota.
struct Adsr {
    a: usize,
    d: usize,
    s: f64,
    r: usize,
}

impl Adsr {
    fn new(env: &Env) -> Self {
        Adsr {
            a: ms_to_samples(env.a),
            d: ms_to_samples(env.d),
            s: env.s,
            r: ms_to_samples(env.r),
        }
    }

    fn held(&self, i: usize) -> f64 {
        if i < self.a {
            i as f64 / self.a as f64
        } else if i < self.a + self.d {
            1.0 - (1.0 - self.s) * (i - self.a) as f64 / self.d as f64
        } else {
            self.s
        }
    }

    /// Nivel en la muestra `i` de una nota que se suelta en `on`.
    fn level(&self, i: usize, on: usize) -> f64 {
        if i < on {
            self.held(i)
        } else if i - on < self.r {
            self.held(on) * (1.0 - (i - on) as f64 / self.r as f64)
        } else {
            0.0
        }
    }
}

/// Mezcla mono a `SAMPLE_RATE`, normalizada a `PEAK_DBFS`, en PCM de 16 bits.
///
/// Los instrumentos con sample necesitan `data`; `compile` la carga para los que suenan.
pub fn render(score: &Score, manifest: &Manifest) -> Vec<i16> {
    let mut len = ms_to_samples(score.length_ms);
    for ev in &score.events {
        let env = &manifest.instruments[&ev.instrument].env;
        len = len.max(ms_to_samples(ev.start_ms) + ms_to_samples(ev.dur_ms) + ms_to_samples(env.r));
    }
    let mut mix = vec![0.0f64; len];
    let n = TABLE_SIZE as f64;

    for ev in &score.events {
        let inst = &manifest.instruments[&ev.instrument];
        let adsr = Adsr::new(&inst.env);
        let (start, on) = (ms_to_samples(ev.start_ms), ms_to_samples(ev.dur_ms));
        let voice = &mut mix[start..start + on + adsr.r];
        match &inst.timbre {
            Timbre::Wave { table, .. } => {
                let freq = 440.0 * libm::pow(2.0, f64::from(ev.midi - 69) / 12.0);
                let step = freq * n / f64::from(SAMPLE_RATE);
                let mut phase = 0.0f64;
                for (i, out) in voice.iter_mut().enumerate() {
                    let idx = phase as usize;
                    let frac = phase - idx as f64;
                    let y = table[idx] + (table[(idx + 1) % TABLE_SIZE] - table[idx]) * frac;
                    *out += y * ev.vel * adsr.level(i, on);
                    phase += step;
                    while phase >= n {
                        phase -= n;
                    }
                }
            }
            Timbre::Sample {
                data, root, path, ..
            } => {
                let data = data
                    .as_ref()
                    .unwrap_or_else(|| panic!("el sample {path} no se cargó; usa compile_project"));
                // Transponer es tocar el sample más rápido o más lento.
                let step = f64::from(data.rate) / f64::from(SAMPLE_RATE)
                    * libm::pow(2.0, f64::from(ev.midi - root) / 12.0);
                let frames = &data.frames;
                let mut pos = 0.0f64;
                for (i, out) in voice.iter_mut().enumerate() {
                    let idx = pos as usize;
                    if idx + 1 >= frames.len() {
                        break;
                    }
                    let frac = pos - idx as f64;
                    let y = frames[idx] + (frames[idx + 1] - frames[idx]) * frac;
                    *out += y * ev.vel * adsr.level(i, on);
                    pos += step;
                }
            }
        }
    }

    let peak = mix
        .iter()
        .fold(0.0f64, |m, x| libm::fmax(m, libm::fabs(*x)));
    if peak == 0.0 {
        return vec![0; len];
    }
    let gain = libm::pow(10.0, PEAK_DBFS / 20.0) / peak;
    mix.iter()
        .map(|x| libm::round(x * gain * f64::from(i16::MAX)) as i16)
        .collect()
}

/// WAV mono de 16 bits a `SAMPLE_RATE`, en memoria.
pub fn encode_wav(pcm: &[i16]) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = Cursor::new(Vec::with_capacity(44 + pcm.len() * 2));
    {
        let mut w = hound::WavWriter::new(&mut bytes, spec).expect("escribir en memoria no falla");
        for s in pcm {
            w.write_sample(*s).expect("escribir en memoria no falla");
        }
        w.finalize().expect("escribir en memoria no falla");
    }
    bytes.into_inner()
}

/// Decodifica un WAV PCM (entero de 8 a 32 bits o float de 32) a mono en [-1, 1].
pub fn decode_wav(bytes: &[u8]) -> Result<SampleData, String> {
    let reader = hound::WavReader::new(Cursor::new(bytes))
        .map_err(|e| format!("no es un WAV que pueda leer: {e}"))?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels.max(1));
    if reader.len() as usize / channels > MAX_SAMPLE_FRAMES {
        return Err("el sample dura más de 10 minutos".into());
    }
    let read_err = |e: hound::Error| format!("WAV dañado: {e}");
    let raw: Vec<f64> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .into_samples::<f32>()
            .map(|s| s.map(f64::from).map_err(read_err))
            .collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = f64::from(1u32 << (spec.bits_per_sample.clamp(1, 32) - 1));
            reader
                .into_samples::<i32>()
                .map(|s| s.map(|v| f64::from(v) / scale).map_err(read_err))
                .collect::<Result<_, _>>()?
        }
    };
    // Estéreo o más canales: el promedio, sumado siempre en el mismo orden.
    let frames = raw
        .chunks(channels)
        .map(|c| c.iter().fold(0.0, |acc, x| acc + x) / channels as f64)
        .collect();
    Ok(SampleData {
        rate: spec.sample_rate,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile;

    const TOML: &str = "[instruments.s]\ncolor = \"#E4572E\"\nwave = \"sin(x)\"\nenv = { a = 0, d = 0, s = 1, r = 0 }\n";

    fn pcm(src: &str) -> Vec<i16> {
        let (m, s) = compile("quetz.toml", TOML, "t.qtz", src, 0).unwrap();
        render(&s, &m)
    }

    #[test]
    fn la4_suena_a_440() {
        let out = pcm("@s part p { la4(1000) }\nplay p");
        assert_eq!(out.len(), 48_000);
        let crossings = out.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!(
            (439..=441).contains(&crossings),
            "{crossings} cruces en 1 s"
        );
    }

    #[test]
    fn pico_normalizado() {
        let out = pcm("@s part p { do(300) re(300, vel: 0.2) }\nplay p");
        let peak = out.iter().map(|x| i32::from(*x).abs()).max().unwrap();
        let dbfs = 20.0 * libm::log10(f64::from(peak) / f64::from(i16::MAX));
        assert!((dbfs - PEAK_DBFS).abs() < 0.01, "{dbfs} dBFS");
    }

    #[test]
    fn silencio_da_ceros() {
        assert!(pcm("@s part p { _(10) }\nplay p").iter().all(|x| *x == 0));
    }

    #[test]
    fn envolvente() {
        let adsr = Adsr::new(&Env {
            a: 1.0,
            d: 1.0,
            s: 0.5,
            r: 1.0,
        });
        assert_eq!(adsr.level(0, 480), 0.0);
        assert_eq!(adsr.level(24, 480), 0.5);
        assert_eq!(adsr.level(72, 480), 0.75);
        assert_eq!(adsr.level(200, 480), 0.5);
        assert_eq!(adsr.level(504, 480), 0.25);
        assert_eq!(adsr.level(600, 480), 0.0);
    }

    #[test]
    fn wav_ida_y_vuelta() {
        let pcm: Vec<i16> = vec![0, 16384, -16384, i16::MAX, i16::MIN];
        let data = decode_wav(&encode_wav(&pcm)).unwrap();
        assert_eq!(data.rate, SAMPLE_RATE);
        assert_eq!(data.frames, vec![0.0, 0.5, -0.5, 32767.0 / 32768.0, -1.0]);
        assert!(decode_wav(b"no soy un wav").is_err());
    }
}
