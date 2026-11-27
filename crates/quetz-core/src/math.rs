//! Matemáticas de Quetz. Todo pasa por `libm` (Rust puro) y nunca por los métodos de `f64`,
//! que llaman a la libm del sistema y dan bits distintos en MSVC, glibc y WASM.

use crate::diag::Span;
use crate::parser::{BinOp, Expr, UnOp};

pub const PI: f64 = core::f64::consts::PI;
pub const TAU: f64 = core::f64::consts::TAU;

/// Error de evaluación: mensaje y dónde ocurrió.
pub type EvalError = (String, Span);

pub fn constant(name: &str) -> Option<f64> {
    match name {
        "pi" => Some(PI),
        "tau" => Some(TAU),
        "e" => Some(core::f64::consts::E),
        _ => None,
    }
}

/// SplitMix64: mezcla 64 bits; base de `rand` y `noise`. Escrito aquí y no tomado de un crate
/// para que la secuencia nunca cambie con una versión nueva.
fn splitmix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Número en [0, 1) que depende solo de `x` y de la semilla global: `rand(3)` siempre da lo mismo.
pub fn rand(seed: u64, x: f64) -> f64 {
    let x = if x == 0.0 { 0.0 } else { x }; // -0 y 0 son la misma semilla
    let h = splitmix(x.to_bits() ^ splitmix(seed));
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// Ruido de valor en 1D, en [0, 1): suave entre enteros y continuo.
pub fn noise(seed: u64, x: f64) -> f64 {
    let i = libm::floor(x);
    let f = x - i;
    let (a, b) = (rand(seed, i), rand(seed, i + 1.0));
    a + (b - a) * (f * f * (3.0 - 2.0 * f))
}

/// Funciones integradas: `None` si el nombre no existe, `Err` si la aridad no cuadra.
/// `seed` es la semilla global de `rand` y `noise`.
pub fn call(name: &str, a: &[f64], seed: u64) -> Option<Result<f64, String>> {
    let arity = |n: usize, v: f64| {
        if a.len() == n {
            Ok(v)
        } else {
            Err(format!("`{name}` recibe {n} argumento(s), no {}", a.len()))
        }
    };
    let x = a.first().copied().unwrap_or(0.0);
    let y = a.get(1).copied().unwrap_or(0.0);
    let z = a.get(2).copied().unwrap_or(0.0);
    Some(match name {
        "sin" => arity(1, libm::sin(x)),
        "cos" => arity(1, libm::cos(x)),
        "tan" => arity(1, libm::tan(x)),
        "asin" => arity(1, libm::asin(x)),
        "acos" => arity(1, libm::acos(x)),
        "atan" => arity(1, libm::atan(x)),
        "atan2" => arity(2, libm::atan2(x, y)),
        "sinh" => arity(1, libm::sinh(x)),
        "cosh" => arity(1, libm::cosh(x)),
        "tanh" => arity(1, libm::tanh(x)),
        "exp" => arity(1, libm::exp(x)),
        "ln" => arity(1, libm::log(x)),
        "log10" => arity(1, libm::log10(x)),
        "log" => arity(2, libm::log(x) / libm::log(y)),
        "sqrt" => arity(1, libm::sqrt(x)),
        "pow" => arity(2, libm::pow(x, y)),
        "abs" => arity(1, libm::fabs(x)),
        "sign" => arity(
            1,
            if x > 0.0 {
                1.0
            } else if x < 0.0 {
                -1.0
            } else {
                0.0
            },
        ),
        "floor" => arity(1, libm::floor(x)),
        "ceil" => arity(1, libm::ceil(x)),
        "round" => arity(1, libm::round(x)),
        "fract" => arity(1, x - libm::floor(x)),
        // Módulo con piso: `mod(-1, 12)` da 11, que es lo útil para alturas.
        "mod" => arity(2, x - y * libm::floor(x / y)),
        "min" => arity(2, libm::fmin(x, y)),
        "max" => arity(2, libm::fmax(x, y)),
        "clamp" => arity(3, libm::fmin(libm::fmax(x, y), z)),
        "lerp" => arity(3, x + (y - x) * z),
        "rand" => arity(1, rand(seed, x)),
        "noise" => arity(1, noise(seed, x)),
        _ => return None,
    })
}

/// Convierte una duración con unidad a milisegundos. `b` es un beat y una fracción (`1/8`)
/// es parte de un compás de 4 beats; las dos necesitan `bpm`.
pub fn to_ms(value: f64, unit: Option<&str>, bpm: Option<f64>) -> Result<f64, String> {
    let beat = || {
        bpm.map(|b| 60_000.0 / b).ok_or_else(|| {
            "los beats y las fracciones necesitan `bpm` en [project] de quetz.toml".to_string()
        })
    };
    match unit {
        None | Some("ms") => Ok(value),
        Some("s") => Ok(value * 1000.0),
        Some("b") => Ok(value * beat()?),
        Some("/") => Ok(value * 4.0 * beat()?),
        Some(u) => Err(format!("unidad desconocida `{u}`: usa `ms`, `s` o `b`")),
    }
}

/// Operación aritmética entre números; `None` si el operador es de patrones.
pub fn arith(op: BinOp, l: f64, r: f64) -> Option<f64> {
    Some(match op {
        BinOp::Add => l + r,
        BinOp::Sub => l - r,
        BinOp::Mul => l * r,
        BinOp::Div => l / r,
        BinOp::Rem => libm::fmod(l, r),
        _ => return None,
    })
}

/// Evalúa una expresión solo numérica, como la fórmula `wave`. `var` resuelve los nombres
/// que no son constantes.
pub fn eval(e: &Expr, var: &dyn Fn(&str) -> Option<f64>) -> Result<f64, EvalError> {
    match e {
        Expr::Num { value, unit, span } => {
            to_ms(*value, unit.as_deref(), None).map_err(|m| (m, *span))
        }
        Expr::Ident { name, span } => var(name)
            .or_else(|| constant(name))
            .ok_or_else(|| (format!("`{name}` no está definido"), *span)),
        Expr::Unary {
            op: UnOp::Neg,
            expr,
            ..
        } => Ok(-eval(expr, var)?),
        Expr::Binary {
            op, left, right, ..
        } => {
            let (l, r) = (eval(left, var)?, eval(right, var)?);
            arith(*op, l, r).ok_or_else(|| ("aquí solo van números".into(), e.span()))
        }
        Expr::Call {
            name,
            name_span,
            args,
            span,
        } => {
            let mut values = Vec::with_capacity(args.len());
            for arg in args {
                if let Some((_, s)) = &arg.name {
                    return Err((
                        "las funciones matemáticas no reciben argumentos con nombre".into(),
                        *s,
                    ));
                }
                values.push(eval(&arg.value, var)?);
            }
            // Las fórmulas del manifiesto usan semilla 0: el timbre no cambia con `--seed`.
            match call(name, &values, 0) {
                Some(r) => r.map_err(|m| (m, *span)),
                None => Err((format!("`{name}` no es una función matemática"), *name_span)),
            }
        }
        other => Err(("aquí solo van números".into(), other.span())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_expr;

    fn ev(src: &str) -> f64 {
        eval(&parse_expr("t", src).unwrap(), &|n| {
            (n == "x").then_some(2.0)
        })
        .unwrap()
    }

    #[test]
    fn funciones_y_constantes() {
        assert_eq!(ev("sin(0) + cos(0)"), 1.0);
        assert_eq!(ev("mod(-1, 12)"), 11.0);
        assert_eq!(ev("sign(-3) + abs(-2)"), 1.0);
        assert_eq!(ev("clamp(5, 0, 1) + lerp(0, 10, 0.5)"), 6.0);
        assert_eq!(ev("log(8, 2)"), 3.0);
        assert_eq!(ev("round(2.5) + fract(1.25)"), 3.25);
        assert_eq!(ev("x * tau / tau"), 2.0);
        assert_eq!(ev("2s + 500ms"), 2500.0);
    }

    #[test]
    fn errores_utiles() {
        let e = parse_expr("t", "pow(2)").unwrap();
        assert!(eval(&e, &|_| None).unwrap_err().0.contains("2 argumento"));
        let e = parse_expr("t", "foo(1)").unwrap();
        assert!(
            eval(&e, &|_| None)
                .unwrap_err()
                .0
                .contains("no es una función")
        );
        let e = parse_expr("t", "3b").unwrap();
        assert!(eval(&e, &|_| None).unwrap_err().0.contains("bpm"));
        let e = parse_expr("t", "do(1)").unwrap();
        assert!(eval(&e, &|_| None).is_err());
    }

    #[test]
    fn azar_determinista() {
        // Valores de referencia: si cambian, cambian todas las canciones que usan `rand` o `noise`.
        assert_eq!(rand(0, 1.0), RAND_0_1);
        assert_eq!(rand(0, 0.0), rand(0, -0.0));
        assert_ne!(rand(0, 1.0), rand(1, 1.0));
        assert_eq!(noise(0, 3.0), rand(0, 3.0));
        let v = noise(0, 2.5);
        assert!((0.0..1.0).contains(&v));
        for i in 0..1000 {
            assert!((0.0..1.0).contains(&rand(7, f64::from(i))));
        }
    }

    const RAND_0_1: f64 = 0.013996059553765816;

    #[test]
    fn unidades_con_bpm() {
        assert_eq!(to_ms(1.0, Some("b"), Some(120.0)), Ok(500.0));
        assert_eq!(to_ms(0.125, Some("/"), Some(120.0)), Ok(250.0));
        assert_eq!(to_ms(2.0, Some("s"), None), Ok(2000.0));
        assert!(to_ms(1.0, Some("min"), None).is_err());
    }
}
