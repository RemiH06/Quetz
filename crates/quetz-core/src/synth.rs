//! Partitura → muestras PCM. Determinista: solo `+ - * /` y `libm`, y las voces se suman en orden de evento.

use crate::eval::Score;
use crate::manifest::{Env, Manifest, TABLE_SIZE, Timbre};

pub const SAMPLE_RATE: u32 = 48_000;
/// Pico de la mezcla normalizada, en dBFS (RF-16).
pub const PEAK_DBFS: f64 = -1.0;

fn ms_to_samples(ms: f64) -> usize {
    libm::round(ms * f64::from(SAMPLE_RATE) / 1000.0) as usize
}

/// Nivel ADSR (lineal) en la muestra `i` de una nota que se suelta en `on`.
fn envelope(env: &Env, i: usize, on: usize) -> f64 {
    let (a, d, r) = (
        ms_to_samples(env.a),
        ms_to_samples(env.d),
        ms_to_samples(env.r),
    );
    let held = |i: usize| {
        if i < a {
            i as f64 / a as f64
        } else if i < a + d {
            1.0 - (1.0 - env.s) * (i - a) as f64 / d as f64
        } else {
            env.s
        }
    };
    if i < on {
        held(i)
    } else if i - on < r {
        held(on) * (1.0 - (i - on) as f64 / r as f64)
    } else {
        0.0
    }
}

/// Mezcla mono a `SAMPLE_RATE`, normalizada a `PEAK_DBFS`, en PCM de 16 bits.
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
        let Timbre::Wave { table, .. } = &inst.timbre else {
            unreachable!("eval rechaza los samples antes de llegar aquí")
        };
        let freq = 440.0 * libm::pow(2.0, f64::from(ev.midi - 69) / 12.0);
        let step = freq * n / f64::from(SAMPLE_RATE);
        let (start, on) = (ms_to_samples(ev.start_ms), ms_to_samples(ev.dur_ms));
        let total = on + ms_to_samples(inst.env.r);
        let mut phase = 0.0f64;
        for (i, out) in mix[start..start + total].iter_mut().enumerate() {
            let idx = phase as usize;
            let frac = phase - idx as f64;
            let y = table[idx] + (table[(idx + 1) % TABLE_SIZE] - table[idx]) * frac;
            *out += y * ev.vel * envelope(&inst.env, i, on);
            phase += step;
            while phase >= n {
                phase -= n;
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
        let env = Env {
            a: 1.0,
            d: 1.0,
            s: 0.5,
            r: 1.0,
        };
        assert_eq!(envelope(&env, 0, 480), 0.0);
        assert_eq!(envelope(&env, 24, 480), 0.5);
        assert_eq!(envelope(&env, 72, 480), 0.75);
        assert_eq!(envelope(&env, 200, 480), 0.5);
        assert_eq!(envelope(&env, 504, 480), 0.25);
        assert_eq!(envelope(&env, 600, 480), 0.0);
    }
}
