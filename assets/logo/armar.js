// Arma el logo a partir del boceto vectorizado con Zootropo:
//   zootropo vectorizar boceto-x4.png --colores 2 --con-fondo --tolerancia 0.8 --area-minima 200 -o boceto-vector.svg
//   node armar.js boceto-vector.svg logo.svg logo-oscuro.svg icono.svg [sigma]
// boceto-x4.png es el boceto a 4x con blur(3px) contrast(8): suaviza el escalón del pixel sin
// cambiar el grosor del trazo. Cada contorno se suaviza (ver `suavizar`) y sale en Bézier. Las
// regiones de papel encerradas se rellenan con el degradado de su pluma. Se asignan por posición
// (coordenadas a 4x), no por número, porque Zootropo puede numerarlas distinto si cambia el boceto.
const fs = require('fs');
const [src, outClaro, outOscuro, outIcono, sigmaArg] = process.argv.slice(2);
// Desviación del suavizado en unidades a 4x: 14 ≈ 3.5 px del boceto, el temblor del mouse en Paint.
// Con 8 aún se ven escalones; mucho más de 14 empieza a redondear las puntas de las plumas.
const SIGMA = Number(sigmaArg ?? 14);
const PASO = 4;

/** Contorno cerrado → mismo contorno sin temblor: remuestreo por longitud de arco, gaussiana
 * circular, RDP y Catmull-Rom a Bézier cúbicas. Las curvas grandes de la mano se quedan. */
function suavizar(puntos) {
  // Remuestreo a paso fijo: la gaussiana necesita puntos equiespaciados.
  const cerrado = [...puntos, puntos[0]];
  const muestras = [];
  let resto = 0;
  for (let i = 0; i + 1 < cerrado.length; i++) {
    const [ax, ay] = cerrado[i];
    const [bx, by] = cerrado[i + 1];
    const largo = Math.hypot(bx - ax, by - ay);
    let t = resto;
    while (t < largo) {
      muestras.push([ax + ((bx - ax) * t) / largo, ay + ((by - ay) * t) / largo]);
      t += PASO;
    }
    resto = t - largo;
  }
  const n = muestras.length;
  if (n < 8) return puntos;
  const radio = Math.min(Math.ceil((3 * SIGMA) / PASO), Math.floor((n - 1) / 2));
  const pesos = [];
  for (let k = -radio; k <= radio; k++) pesos.push(Math.exp(-((k * PASO) ** 2) / (2 * SIGMA * SIGMA)));
  const total = pesos.reduce((a, b) => a + b, 0);
  const lisos = muestras.map((_, i) => {
    let x = 0;
    let y = 0;
    for (let k = -radio; k <= radio; k++) {
      const [px, py] = muestras[(i + k + n) % n];
      x += px * pesos[k + radio];
      y += py * pesos[k + radio];
    }
    return [x / total, y / total];
  });
  // RDP en dos mitades (un contorno cerrado no tiene extremos propios).
  const mitad = Math.floor(n / 2);
  const simples = [...rdp(lisos.slice(0, mitad + 1), 1.5).slice(0, -1), ...rdp([...lisos.slice(mitad), lisos[0]], 1.5).slice(0, -1)];
  return simples;
}

function rdp(p, tol) {
  if (p.length < 3) return p;
  const [ax, ay] = p[0];
  const [bx, by] = p[p.length - 1];
  const largo = Math.hypot(bx - ax, by - ay) || 1;
  let peor = 0;
  let indice = 0;
  for (let i = 1; i < p.length - 1; i++) {
    const d = Math.abs((bx - ax) * (ay - p[i][1]) - (ax - p[i][0]) * (by - ay)) / largo;
    if (d > peor) [peor, indice] = [d, i];
  }
  if (peor <= tol) return [p[0], p[p.length - 1]];
  return [...rdp(p.slice(0, indice + 1), tol).slice(0, -1), ...rdp(p.slice(indice), tol)];
}

/** Puntos de un contorno cerrado → `d` con Catmull-Rom (pasa por cada punto) como Bézier cúbicas. */
function bezier(p) {
  const n = p.length;
  const f = (v) => Math.round(v * 10) / 10;
  let d = `M${f(p[0][0])} ${f(p[0][1])}`;
  for (let i = 0; i < n; i++) {
    const [p0, p1, p2, p3] = [p[(i - 1 + n) % n], p[i], p[(i + 1) % n], p[(i + 2) % n]];
    const c1 = [p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6];
    const c2 = [p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6];
    d += `C${f(c1[0])} ${f(c1[1])} ${f(c2[0])} ${f(c2[1])} ${f(p2[0])} ${f(p2[1])}`;
  }
  return `${d}Z`;
}

const liso = (d) =>
  d
    .split('M')
    .filter(Boolean)
    .map((s) => {
      const n = s.match(/-?[\d.]+/g).map(Number);
      const puntos = [];
      for (let k = 0; k < n.length; k += 2) puntos.push([n[k], n[k + 1]]);
      return bezier(suavizar(puntos));
    })
    .join('');

const regiones = [...fs.readFileSync(src, 'utf8').matchAll(/<path fill="([^"]+)"[^>]* d="([^"]+)"/g)]
  .map(([, fill, d]) => {
    const n = d.match(/-?[\d.]+/g).map(Number);
    let x = 0;
    let y = 0;
    for (let k = 0; k < n.length; k += 2) {
      x += n[k];
      y += n[k + 1];
    }
    return { fill, d, x: x / (n.length / 2), y: y / (n.length / 2), subs: d.split('M').length - 1 };
  });
const tinta = regiones.find((r) => parseInt(r.fill.slice(1, 3), 16) < 0x80);
// El papel exterior tiene dos contornos (el marco y el hueco de la Q); las regiones encerradas, uno.
const papel = regiones.filter((r) => r !== tinta && r.subs === 1);

const cerca = (r, cx, cy, radio) => Math.hypot(r.x - cx, r.y - cy) < radio;
const grupo = (r) =>
  cerca(r, 1300, 300, 150) ? 'cabezaDer'
  : cerca(r, 450, 1770, 190) ? 'cabezaIzq'
  : cerca(r, 930, 1600, 130) ? 'cabezaCruz'
  : r.x > 1250 && r.y > 1700 ? 'cruz'
  : r.x < 1000 && r.y < 1700 ? 'izq'
  : 'der';
const relleno = {
  izq: 'url(#izq)',
  der: 'url(#der)',
  cruz: 'url(#cruz)',
  cabezaIzq: '#D9342B',
  cabezaDer: '#2E9E4F',
  cabezaCruz: '#4A4A4A',
};
const grupos = {};
for (const r of papel) (grupos[grupo(r)] ??= []).push(r);
for (const [g, rs] of Object.entries(grupos)) {
  console.log(g.padEnd(10), rs.map((r) => `${r.x | 0},${r.y | 0}`).join('  '));
}

// Cada relleno lleva un trazo de su mismo color que lo ensancha bajo la tinta: suavizados por
// separado, papel y tinta podrían dejar rendijas blancas entre ellos.
// Sin tinta (`colorTinta` null) es el ícono: a 16 px la tinta se empasta, así que se quita y los
// rellenos engordan hasta tragarse el hueco de los ejes. Lienzo cuadrado.
const svg = (colorTinta) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${colorTinta ? '76 46 1656 2096' : '-144 46 2096 2096'}">
  <title>Quetz</title>
  <!-- Trazos del boceto de Remi, vectorizados con Zootropo; ver armar.js. -->
  <defs>
    <linearGradient id="izq" gradientUnits="userSpaceOnUse" x1="420" y1="1720" x2="1020" y2="100">
      <stop offset="0" stop-color="#D9342B"/><stop offset="1" stop-color="#B8D432"/>
    </linearGradient>
    <linearGradient id="der" gradientUnits="userSpaceOnUse" x1="1300" y1="300" x2="740" y2="2000">
      <stop offset="0" stop-color="#2E9E4F"/><stop offset="0.3" stop-color="#2A8FA8"/><stop offset="0.58" stop-color="#5A52C6"/><stop offset="0.86" stop-color="#C8338E"/>
    </linearGradient>
    <linearGradient id="cruz" gradientUnits="userSpaceOnUse" x1="940" y1="1600" x2="1700" y2="2100">
      <stop offset="0" stop-color="#1E1E1E"/><stop offset="1" stop-color="#D2D2D2"/>
    </linearGradient>
  </defs>
${Object.entries(grupos).map(([g, rs]) => `  <path fill="${relleno[g]}" stroke="${relleno[g]}" stroke-width="${colorTinta ? 10 : 90}" stroke-linejoin="round" d="${rs.map((r) => liso(r.d)).join('')}"/>`).join('\n')}
${colorTinta ? `  <path fill="${colorTinta}" fill-rule="evenodd" d="${liso(tinta.d)}"/>
` : ''}</svg>
`;
fs.writeFileSync(outClaro, svg('#1C1C1C'));
fs.writeFileSync(outOscuro, svg('#E6E3DC'));
if (outIcono) fs.writeFileSync(outIcono, svg(null));
