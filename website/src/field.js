// Beside the sentence that says why Fortis exists, a field of points gathers into a brain (think), flows into documents (know) and then
// into a name being signed on a line (responsibility). It is drawn once through when first seen and rests on the signature; each word
// brings its shape back. It stops when nobody can see it. A reader who wants it still gets the shapes without the movement, and without
// this script the sentence stands alone. The signature is a flourish, and nobody's.
(function () {
  const section = document.querySelector('.creed');
  if (!section || !('IntersectionObserver' in window) || !('ResizeObserver' in window)) return;
  const still = matchMedia('(prefers-reduced-motion: reduce)'), say = section.querySelector('.creed-say'), wrap = section.querySelector('.wrap');
  const canvas = document.createElement('canvas'), ctx = canvas.getContext('2d');
  if (!ctx) return;
  canvas.className = 'creed-field';
  canvas.setAttribute('aria-hidden', 'true');
  section.prepend(canvas);
  const words = [...say.querySelectorAll('b')].map((b, i) => {
    const button = document.createElement('button');
    button.type = 'button';
    button.textContent = b.textContent;
    button.setAttribute('aria-pressed', 'false');
    button.addEventListener('click', () => { playing = false; show(i); });
    b.replaceWith(button);
    return button;
  });

  // ---- the shapes: lines through points, in a box from -50 to 50 ------------------------------------------------------
  let seed = 7;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const between = (a, b) => a + random() * (b - a);
  // a smooth line through POINTS, as [x, y] a quarter of a unit apart
  function curve(points, closed) {
    const n = points.length, at = i => closed ? points[(i + n) % n] : points[Math.max(0, Math.min(n - 1, i))], fine = [];
    for (let i = 0; i < (closed ? n : n - 1); i++) {
      const [a, b, c, d] = [at(i - 1), at(i), at(i + 1), at(i + 2)];
      for (let k = 0; k < 60; k++) {
        const t = k / 60, f = j => .5 * (2 * b[j] + (c[j] - a[j]) * t + (2 * a[j] - 5 * b[j] + 4 * c[j] - d[j]) * t * t + (3 * b[j] - a[j] - 3 * c[j] + d[j]) * t * t * t);
        fine.push([f(0), f(1)]);
      }
    }
    fine.push(at(closed ? 0 : n - 1));
    return even(fine);
  }
  function even(line) {
    const out = [line[0]];
    let left = .25;
    for (let i = 1; i < line.length; i++) {
      let [x, y] = line[i - 1];
      const [u, v] = line[i];
      let d = Math.hypot(u - x, v - y);
      while (d >= left) { x += (u - x) * left / d; y += (v - y) * left / d; out.push([x, y]); d -= left; left = .25; }
      left -= d;
    }
    return out;
  }
  const straight = (...points) => even(points);
  function inside(polygon, x, y) {
    let odd = false;
    for (let i = 0, j = polygon.length - 1; i < polygon.length; j = i++) {
      const [a, b] = polygon[i], [c, d] = polygon[j];
      if ((b > y) !== (d > y) && x < (c - a) * (y - b) / (d - b) + a) odd = !odd;
    }
    return odd;
  }
  // the points of a shape: {x, y, z, warm, t}; KEEP of a line's points are used, so a line can be denser than another
  function add(cloud, line, {z = 0, warm = 0, t = -1, keep = 1, loose = .22} = {}) {
    line.forEach(([x, y], i) => {
      if (random() > keep) return;
      cloud.push({x: x + between(-loose, loose), y: y + between(-loose, loose), z: typeof z === 'function' ? z(x, y) : z, warm, t: t === 'along' ? i / line.length : t});
    });
  }

  function brain() {
    const cloud = [], dome = (x, y) => 24 * Math.sqrt(Math.max(0, 1 - (x * x) / 2300 - ((y + 10) * (y + 10)) / 1250));
    const base = curve([[-45, -2], [-43, -19], [-31, -33], [-11, -41], [11, -41], [30, -33], [42, -18], [45, 0], [39, 13], [24, 17], [10, 17], [-4, 25], [-19, 26], [-28, 18], [-39, 12]], true);
    const edge = base.map(([x, y], i) => {                                    // the folds at its edge: round outside, sharp where two meet
      const turn = Math.abs(Math.sin(i / base.length * Math.PI * 17)), r = Math.hypot(x, y + 8), out = 1 + (Math.sqrt(turn) * 3.6 - 1.6) / r;
      return [x * out, (y + 8) * out - 8];
    });
    add(cloud, even(edge), {keep: 1, loose: .3});
    const folds = [
      [[-29, 15], [-17, 8], [-4, 3], [9, -1], [20, -5], [25, -12]],
      [[3, -40], [0, -31], [5, -23], [0, -14], [2, -5]], [[-11, -38], [-14, -29], [-9, -21], [-14, -12], [-11, -2]],
      [[17, -37], [14, -29], [19, -22], [14, -14]], [[-37, -23], [-29, -26], [-26, -19], [-19, -20]], [[-27, -32], [-23, -26], [-17, -28]],
      [[-42, -9], [-33, -12], [-27, -7], [-19, -10]], [[-40, 4], [-31, 1], [-24, 4], [-17, 0]], [[30, -31], [26, -23], [32, -16], [27, -8], [31, 0]],
      [[41, -14], [36, -8], [40, 0], [34, 7]], [[-21, 20], [-12, 15], [-4, 17], [5, 10], [13, 12], [21, 6], [30, 9]], [[-17, 3], [-9, -2], [-4, 1]]];
    folds.forEach(f => add(cloud, curve(f), {z: dome, keep: .92, loose: .3}));
    add(cloud, curve([[13, 19], [17, 31], [28, 35], [38, 29], [40, 16]]), {z: 4, keep: .95});                         // the cerebellum, with its fine leaves
    [[[17, 21], [27, 23], [38, 19]], [[17, 26], [28, 28], [38, 24]], [[21, 31], [29, 32], [35, 29]]].forEach(f => add(cloud, curve(f), {z: 10, keep: .7}));
    add(cloud, curve([[0, 25], [4, 33], [4, 42], [2, 48]]), {keep: .9});                                             // the stem
    add(cloud, curve([[13, 24], [14, 33], [13, 42], [12, 48]]), {keep: .9});
    for (let n = 0; n < 420;) {
      const x = between(-44, 44), y = between(-40, 24);
      if (inside(base, x, y)) { cloud.push({x, y, z: dome(x, y) * between(-1, 1), warm: 0, t: -1}); n++; }
    }
    return {cloud, sway: .34, near: 5.4, most: 1500};
  }

  function documents() {
    const cloud = [];
    const sheet = (cx, cy, turn, z, over, full) => {
      const c = Math.cos(turn), s = Math.sin(turn), put = ([x, y]) => [cx + x * c - y * s, cy + x * s + y * c];
      const clear = line => line.filter(([x, y]) => !over.some(p => inside(p, x, y)));
      const corners = [[-22, -31], [11, -31], [22, -20], [22, 31], [-22, 31]];
      const draw = (points, how) => add(cloud, clear(straight(...points.map(put))), {z, ...how});
      draw([...corners, corners[0]], {keep: full ? 1 : .7});
      draw([[11, -31], [11, -20], [22, -20]], {keep: full ? 1 : .7});
      draw([[-16, -22], [3, -22]], {keep: 1, loose: .7});                                                            // a heading, then words in lines
      [[7, 5, 9, 6, 4], [5, 10, 6, 8], [9, 4, 7, 5, 5], [6, 7, 5], [8, 5, 10, 6], [4, 9, 7, 9], [7, 6, 8, 7], [10, 5]].forEach((row, i) => {
        let x = -16;
        row.forEach(w => { if (x + w <= 17) draw([[x, -13 + i * 5.4], [x + w, -13 + i * 5.4]], {keep: full ? .95 : .5, loose: .34}); x += w + 2; });
      });
      const grown = corners.map(([x, y]) => put([x + Math.sign(x) * 1.6, y + Math.sign(y) * 1.6]));
      return grown;
    };
    const front = sheet(0, 4, 0, 14, [], true), right = sheet(19, -3, .2, -4, [front], false);
    sheet(-19, -3, -.2, -14, [front, right], false);
    return {cloud, sway: .3, near: 0, most: 0};
  }

  // the name: its line is written from one end to the other by the pen
  const name = curve([[-40, 12], [-34, -2], [-26, -24], [-20, -33], [-17, -27], [-23, -9], [-30, 10], [-27, 16], [-20, 6], [-14, -2], [-11, 0], [-14, 9], [-10, 12], [-4, 4], [0, -3], [2, 1], [0, 10], [5, 10],
    [11, -8], [17, -27], [20, -31], [20, -22], [13, 0], [10, 12], [15, 12], [20, 4], [24, 3], [23, 10], [28, 10], [33, 5], [37, 6]]).map(([x, y]) => [x * .86 - 4.5 - y * .1, y * .86 + 1.5]);
  const PEN = -.95;                                                           // the pen leans to the right, as a hand holds it
  function signature() {
    const cloud = [];
    add(cloud, name, {warm: 1, t: 'along', loose: .5});
    add(cloud, name, {warm: 1, t: 'along', loose: .25});
    add(cloud, straight([-48, 18], [48, 18]), {keep: .8, loose: .12});
    add(cloud, straight([-47, 8], [-42, 14]), {loose: .2});
    add(cloud, straight([-42, 8], [-47, 14]), {loose: .2});
    const c = Math.cos(PEN), s = Math.sin(PEN), turn = line => line.map(([u, v]) => [u * c - v * s, u * s + v * c]);
    [[[0, 0], [9, 3.1], [11, 2.3], [11, -2.3], [9, -3.1], [0, 0]], [[1, 0], [7, 0]], [[12, 2.9], [36, 2.9], [38.5, 1.8], [38.5, -1.8], [36, -2.9], [12, -2.9], [12, 2.9]], [[28, 2.9], [28, -2.9]]]
      .forEach(line => add(cloud, turn(straight(...line)), {t: 2, loose: .15}));
    return {cloud, sway: .07, near: 0, most: 0};
  }

  // ---- the points ------------------------------------------------------------------------------------------------------
  let shapes = null, count = 0, at = 2, playing = false, clock = 0, since = 0, last = 0, raf = 0, seen = false, shown = 0, heat = 0;
  let X, Y, U, V, speed, phase, size, warm, ink;                               // where each point is, how it moves, and what it is
  let width = 0, height = 0, ratio = 1, cx = 0, cy = 0, scale = 1, edge = 0, below = false, px = -1e4, py = -1e4;
  const dots = [], halos = [], STEPS = 8;

  function pick(shape) {                                                       // COUNT points of a shape, evenly, in an order that keeps neighbours together
    const {cloud} = shape, out = {...shape, x: new Float32Array(count), y: new Float32Array(count), z: new Float32Array(count), warm: new Float32Array(count), t: new Float32Array(count)};
    const chosen = Array.from({length: count}, (_, i) => cloud[Math.floor(i * cloud.length / count)]);
    chosen.map(p => [p.x + p.y * .35 + between(-9, 9), p]).sort((a, b) => a[0] - b[0]).forEach(([, p], i) => { out.x[i] = p.x; out.y[i] = p.y; out.z[i] = p.z; out.warm[i] = p.warm; out.t[i] = p.t; });
    const links = [];
    for (let i = 0; shape.near && i < count; i++) for (let j = i + 1, n = 0; j < count && n < 3; j++) {
      const d = Math.hypot(out.x[i] - out.x[j], out.y[i] - out.y[j], (out.z[i] - out.z[j]) * .5);
      if (d < shape.near && d > 2 && random() < .3) { links.push(i, j); n++; }
    }
    out.links = Uint16Array.from(links.slice(0, shape.most * 2));
    return out;
  }
  function glow(radius, stops) {
    const c = document.createElement('canvas'), g = c.getContext('2d'), fill = g.createRadialGradient(radius, radius, 0, radius, radius, radius);
    c.width = c.height = radius * 2;
    stops.forEach(([offset, colour]) => fill.addColorStop(offset, colour));
    g.fillStyle = fill;
    g.fillRect(0, 0, radius * 2, radius * 2);
    return c;
  }
  function make() {
    count = innerWidth < 1000 ? 700 : 1500;
    shapes = [brain(), documents(), signature()].map(pick);
    [X, Y, U, V, speed, phase, size, warm, ink] = Array.from({length: 9}, () => new Float32Array(count));
    for (let i = 0; i < count; i++) { speed[i] = between(4.2, 8); phase[i] = between(0, 6.283); size[i] = random() < .07 ? between(7, 10) : between(3.2, 5.4); ink[i] = random(); }
    for (let k = 0; k <= STEPS; k++) {
      const mix = (a, b) => Math.round(a + (b - a) * k / STEPS), rgb = `${mix(112, 255)},${mix(192, 176)},${mix(255, 84)}`;
      dots.push(glow(32, [[0, `rgba(${mix(240, 255)},${mix(250, 244)},${mix(255, 220)},1)`], [.16, `rgba(${mix(190, 255)},${mix(228, 214)},${mix(255, 150)},.95)`], [.34, `rgba(${rgb},.34)`], [1, `rgba(${rgb},0)`]]));
    }
    halos.push(glow(128, [[0, 'rgba(72,150,235,.34)'], [.5, 'rgba(72,150,235,.1)'], [1, 'rgba(72,150,235,0)']]), glow(128, [[0, 'rgba(236,150,60,.2)'], [.5, 'rgba(236,150,60,.05)'], [1, 'rgba(236,160,70,0)']]));
  }

  function measure() {
    const box = section.getBoundingClientRect(), words = say.getBoundingClientRect(), page = wrap.getBoundingClientRect(), pad = parseFloat(getComputedStyle(wrap).paddingRight);
    width = box.width; height = box.height;
    ratio = Math.min(2, devicePixelRatio || 1);
    canvas.width = Math.round(width * ratio); canvas.height = Math.round(height * ratio);
    below = innerWidth < 1000;
    const end = wrap.lastElementChild.getBoundingClientRect().bottom - box.top;
    const left = below ? page.left + pad : words.right, right = page.right - pad - box.left, top = below ? end + 12 : 36, bottom = height - (below ? 20 : 36);
    edge = below ? end : left;
    cx = (left + right) / 2; cy = (top + bottom) / 2;
    scale = Math.min((right - left) / 100, (bottom - top) / 100, 6.2);
  }

  // where the pen is when PART of the name is written; it rests a little above the end
  const pen = {x: 0, y: 0, part: 1};
  function hold() {
    pen.part = still.matches ? 1 : Math.max(0, Math.min(1, (since - .75) / 2.3));
    const p = name[Math.min(name.length - 1, Math.floor(pen.part * name.length))], lift = still.matches ? 1 : Math.max(0, Math.min(1, (since - 3.1) / .7));
    pen.x = p[0] + lift * 3; pen.y = p[1] - lift * 4;
  }

  function step(dt, jump) {
    const shape = shapes[at], turn = still.matches ? 0 : Math.sin(clock * .55) * shape.sway, c = Math.cos(turn), s = Math.sin(turn), stir = jump ? 0 : Math.max(0, 1 - since / 1.1) * 900;
    if (at === 2) hold();
    for (let i = 0; i < count; i++) {
      let x = shape.x[i], y = shape.y[i], z = shape.z[i];
      const t = shape.t[i];
      if (t === 2) { x += pen.x; y += pen.y; }
      else if (at === 2 && t >= 0 && t > pen.part) {                            // what is not yet written is still in the pen
        const u = 13 + ink[i] * 22, v = Math.sin(phase[i]) * 1.8, a = Math.cos(PEN), b = Math.sin(PEN);
        x = pen.x + u * a - v * b; y = pen.y + u * b + v * a;
      }
      const depth = z * c - x * s, far = 1 + depth * .0022, drift = still.matches ? 0 : 1.1;
      const tx = cx + (x * c + z * s) * scale * far + Math.sin(clock * .7 + phase[i]) * drift, ty = cy + y * scale * far + Math.cos(clock * .6 + phase[i] * 1.7) * drift;
      if (jump) { X[i] = tx; Y[i] = ty; U[i] = V[i] = 0; warm[i] = shape.warm[i]; continue; }
      const w = at !== 2 || t < 0 || since < .5 ? speed[i] : t === 2 ? 17 : speed[i] * 1.6;       // the pen is held firmly
      U[i] += ((tx - X[i]) * w * w - U[i] * 1.8 * w + (Math.sin(Y[i] * .013 + phase[i] * .4 + clock) - (Y[i] - cy) * .004) * stir) * dt;
      V[i] += ((ty - Y[i]) * w * w - V[i] * 1.8 * w + (Math.cos(X[i] * .013 + phase[i] * .4 + clock) + (X[i] - cx) * .004) * stir) * dt;
      const dx = X[i] - px, dy = Y[i] - py, d = dx * dx + dy * dy;
      if (d < 8100) { const push = (1 - d / 8100) * 1500 * dt / (Math.sqrt(d) + 1); U[i] += dx * push; V[i] += dy * push; }
      X[i] += U[i] * dt; Y[i] += V[i] * dt;
      warm[i] += (shape.warm[i] - warm[i]) * Math.min(1, dt * 4);
    }
  }

  const inPen = i => at === 2 && shapes[2].t[i] > pen.part && shapes[2].t[i] < 2;
  function draw() {
    const shape = shapes[at], formed = still.matches ? 1 : Math.max(0, Math.min(1, (since - .5) / .9));
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.globalCompositeOperation = 'source-over';
    ctx.globalAlpha = 1;
    ctx.clearRect(0, 0, width, height);
    ctx.globalCompositeOperation = 'lighter';
    const reach = scale * 74, hot = heat;
    ctx.globalAlpha = shown * (1 - hot * .35);
    ctx.drawImage(halos[0], cx - reach, cy - reach, reach * 2, reach * 2);
    if (hot) { ctx.globalAlpha = shown * hot * .7; ctx.drawImage(halos[1], cx - reach, cy - reach, reach * 2, reach * 2); }
    if (shape.links.length && formed) {
      const most = (shape.near * scale * 1.5) ** 2;
      ctx.globalAlpha = shown * formed;
      ctx.strokeStyle = 'rgba(120,190,255,.2)';
      ctx.lineWidth = .8;
      ctx.beginPath();
      for (let k = 0; k < shape.links.length; k += 2) {
        const i = shape.links[k], j = shape.links[k + 1], dx = X[i] - X[j], dy = Y[i] - Y[j];
        if (dx * dx + dy * dy < most) { ctx.moveTo(X[i], Y[i]); ctx.lineTo(X[j], Y[j]); }
      }
      ctx.stroke();
    }
    if (!still.matches) {                                                     // a short trail behind what moves fast
      ctx.globalAlpha = shown;
      ctx.strokeStyle = at === 2 ? 'rgba(255,196,120,.2)' : 'rgba(130,200,255,.2)';
      ctx.lineWidth = 1;
      ctx.beginPath();
      for (let i = 0; i < count; i++) if (U[i] * U[i] + V[i] * V[i] > 2500 && !(inPen(i) && since > .6) && (below ? Y[i] > edge : X[i] > edge)) { ctx.moveTo(X[i], Y[i]); ctx.lineTo(X[i] - U[i] * .07, Y[i] - V[i] * .07); }
      ctx.stroke();
    }
    for (let i = 0; i < count; i++) {
      const wave = at === 0 ? Math.sin(X[i] * .016 + Y[i] * .011 - clock * 2.6) : at === 1 ? Math.sin(Y[i] * .02 - clock * 2.2) : Math.sin(X[i] * .012 - clock * 1.3);
      const lit = still.matches ? .85 : .62 + .38 * wave * wave * wave, room = ((below ? Y[i] : X[i]) - edge) / 50 + 1;       // faint where the words are
      ctx.globalAlpha = shown * lit * (room < .1 ? .1 : room > 1 ? 1 : room);
      if (inPen(i)) ctx.globalAlpha *= .05 + .6 * Math.max(0, 1 - since / .6);
      const r = size[i] * (1 + shape.z[i] * .008) * (lit * .3 + (below ? .62 : .8));
      ctx.drawImage(dots[Math.round(warm[i] * STEPS)], X[i] - r, Y[i] - r, r * 2, r * 2);
    }
  }

  function show(i) {
    at = i; since = 0;
    words.forEach((word, k) => word.setAttribute('aria-pressed', String(k === i)));
    if (!shapes) ready();
    if (still.matches) { shown = 1; heat = i === 2 ? 1 : 0; step(0, true); draw(); }
  }
  function frame(now) {
    raf = requestAnimationFrame(frame);
    const dt = Math.min(.033, (now - last) / 1000);
    last = now; clock += dt; since += dt; shown = Math.min(1, shown + dt * 1.4); heat += ((at === 2 ? 1 : 0) - heat) * Math.min(1, dt * 2.4);
    if (playing && since > 3.3) { show(at + 1); playing = at < 2; }
    step(dt, false);
    draw();
  }
  function run(on) {
    cancelAnimationFrame(raf);
    raf = 0;
    if (on && !still.matches) { last = performance.now(); raf = requestAnimationFrame(frame); }
  }
  function ready() {
    make();
    measure();
    for (let i = 0; i < count; i++) { const a = random() * 6.283, r = scale * between(20, 72); X[i] = cx + Math.cos(a) * r; Y[i] = cy + Math.sin(a) * r * .8; }
  }
  let visible = false;
  new IntersectionObserver(entries => {
    const now = entries[entries.length - 1];
    visible = now.isIntersecting;
    if (visible && !shapes) { ready(); if (still.matches) show(2); }
    if (!seen && !still.matches && now.intersectionRatio > .34) { seen = true; if (at === 2 && since === 0) { playing = true; show(0); } }
    run(visible && seen && !document.hidden);
  }, {threshold: [0, .35]}).observe(section);
  document.addEventListener('visibilitychange', () => run(visible && seen && !document.hidden));
  still.addEventListener('change', () => { if (shapes) { playing = false; show(2); run(visible && seen); } });
  new ResizeObserver(() => { if (!shapes) return; measure(); if (still.matches) { step(0, true); draw(); } }).observe(section);
  section.addEventListener('pointermove', event => { if (event.pointerType !== 'mouse') return; const box = section.getBoundingClientRect(); px = event.clientX - box.left; py = event.clientY - box.top; });
  section.addEventListener('pointerleave', () => { px = py = -1e4; });
})();
