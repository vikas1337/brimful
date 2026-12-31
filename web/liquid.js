// Everything liquid: a small wave simulation, and the glasses it sloshes in.

const calm = matchMedia('(prefers-reduced-motion: reduce)');
const night = matchMedia('(prefers-color-scheme: dark)');

const toward = (now, want, rate, dt) => want + (now - want) * Math.exp(-rate * dt);

/** Warm drinks may glow, cool ones look like paint if they do. */
export const vivid = hue => .87 + .17 * Math.cos((hue - 60) * Math.PI / 180);
/** The short way around the colour wheel: blue and orange meet in green, as they do in a glass. */
const turn = (from, to) => (to - from + 540) % 360 - 180;

// Lightness and strength. Bright juice by day, deep syrup by night: text stays readable on both.
// The third number turns the hue: drinks look different where they are deep.
const DAY = { top: [.85, .125, 4], body: [.78, .15, 0], deep: [.68, .165, -16], far: [.9, .08, 6], line: [.97, .04, 0] };
const NIGHT = { top: [.59, .13, -4], body: [.51, .13, -10], deep: [.35, .1, -22], far: [.42, .105, -8], line: [.8, .11, 2] };
const paint = (hue, tone, alpha = 1) => {
  const [light, strong, lean] = (night.matches ? NIGHT : DAY)[tone];
  return `oklch(${light} ${(strong * vivid(hue)).toFixed(3)} ${(hue + lean).toFixed(1)} / ${alpha})`;
};
const ink = alpha => night.matches ? `rgb(250 238 218 / ${alpha})` : `rgb(43 24 16 / ${alpha})`;

/** A body of liquid in a box. Heights are in pixels, upwards. */
class Water {
  constructor(hue, level) {
    this.hue = this.drink = hue; // what is in here, and what is being poured in
    this.level = this.want = level; // 0 is empty, 1 is full to the brim
    this.pour = this.flow = 0; // wanted and present strength of a stream falling in
    this.mouth = .5; // where the stream falls, across the width
    this.bubbles = [];
    this.drops = [];
    this.time = Math.random() * 99;
    this.size(100, 100);
  }

  size(w, h) {
    const n = Math.max(14, Math.min(200, Math.round(w / 7)));
    if (this.wave?.length !== n) {
      this.wave = new Float32Array(n);
      this.speed = new Float32Array(n);
      this.force = new Float32Array(n);
    }
    this.w = w;
    this.h = h;
  }

  /** Pushes the surface up (or down) around x. */
  poke(x, force, wide = 12) {
    if (calm.matches) return;
    const dx = this.w / (this.speed.length - 1);
    this.speed.forEach((_, i) => { this.speed[i] += force * Math.exp(-(((i * dx - x) / wide) ** 2)); });
  }

  /** Tilts everything: one side up, the other down. */
  slosh(force) {
    if (calm.matches) return;
    const last = this.speed.length - 1;
    this.speed.forEach((_, i) => { this.speed[i] += force * (i / last - .5) * 2; });
  }

  get restless() {
    return Math.abs(this.want - this.level) > .0004 || this.pour > 0 || this.flow > .01 || this.bubbles.length > 0 || this.drops.length > 0
      || Math.abs(turn(this.hue, this.drink)) > .5
      || this.speed.some(v => Math.abs(v) > .6) || this.wave.some(y => Math.abs(y) > .12);
  }

  step(dt) {
    const { wave, speed, force, w, h } = this, n = wave.length, dx = w / (n - 1);
    this.time += dt;
    this.level = toward(this.level, this.want, 5.5, dt);
    this.flow = toward(this.flow, this.pour, 8, dt);
    this.hue = (toward(this.hue, this.hue + turn(this.hue, this.drink), 4, dt) + 360) % 360;
    if (calm.matches) return;

    const top = this.level * h;
    if (this.flow > .03) {
      const x = this.mouth * w;
      this.poke(x + (Math.random() - .5) * 6, -(26 + 46 * Math.random()) * this.flow, 6);
      if (Math.random() < dt * 30 * this.flow) this.bubble(x + (Math.random() - .5) * 26, top - 8 - Math.random() * Math.min(60, top * .6));
      if (Math.random() < dt * 16 * this.flow) this.drops.push({ x, y: top + 2, r: 1 + Math.random() * 1.7, vx: (Math.random() - .5) * 90, vy: 60 + Math.random() * 90 });
    }
    // A wave spreads to its neighbours, gravity pulls it flat, friction calms it, small ripples first.
    const spread = Math.min((150 + w * .3) / dx, 100) ** 2, limit = Math.min(h * .2, 46);
    // In small steps, however slow the frames are: big ones make the surface explode.
    const parts = Math.ceil(dt / .008), t = dt / parts;
    for (let part = 0; part < parts; part++) {
      let mean = 0;
      for (let i = 0; i < n; i++) {
        const l = i ? i - 1 : 0, r = i < n - 1 ? i + 1 : i;
        force[i] = spread * (wave[l] + wave[r] - 2 * wave[i]) - 6 * wave[i] - 1.25 * speed[i] + 16 * (speed[l] + speed[r] - 2 * speed[i]);
      }
      for (let i = 0; i < n; i++) {
        speed[i] += force[i] * t;
        wave[i] = Math.max(-limit, Math.min(limit, wave[i] + speed[i] * t));
        mean += wave[i] / n;
      }
      for (let i = 0; i < n; i++) wave[i] -= mean; // Liquid moves, it doesn't grow.
    }
    this.bubbles = this.bubbles.filter(b => {
      b.y += b.v * dt;
      b.x += Math.sin(this.time * 5 + b.r * 9) * dt * 9;
      const up = b.y >= top + this.at(b.x) - b.r;
      if (up) this.poke(b.x, b.r * 4, 5);
      return !up;
    });
    this.drops = this.drops.filter(d => {
      d.vy -= 620 * dt;
      d.x += d.vx * dt;
      d.y += d.vy * dt;
      const back = d.vy < 0 && d.y <= top + this.at(d.x);
      if (back) this.poke(d.x, -14, 5);
      return !back;
    });
  }

  bubble(x, y) {
    if (!calm.matches && this.bubbles.length < 60 && y > 4) this.bubbles.push({ x, y, r: 1.2 + Math.random() ** 2 * 4, v: 34 + Math.random() * 60 });
  }

  at(x) {
    const last = this.wave.length - 1;
    return this.wave[Math.max(0, Math.min(last, Math.round(x / this.w * last)))];
  }

  /** Draws the liquid with the box's top left corner at x, y. The caller clips. */
  draw(c, x, y) {
    const { wave, w, h, hue, drink } = this, n = wave.length, dx = w / (n - 1);
    const bottom = y + h, top = bottom - this.level * h;
    const surface = (height, lift) => {
      c.beginPath();
      c.moveTo(x - 4, top - lift - height(0));
      for (let i = 1; i < n; i++) {
        const a = top - lift - height(i - 1), b = top - lift - height(i);
        c.quadraticCurveTo(x + (i - 1) * dx, a, x + (i - .5) * dx, (a + b) / 2);
      }
      c.lineTo(x + w + 4, top - lift - height(n - 1));
    };
    const close = () => {
      c.lineTo(x + w + 4, bottom + 4);
      c.lineTo(x - 4, bottom + 4);
      c.closePath();
    };
    if (this.level * h < .5 && this.flow < .03) return;

    // The far edge of the surface, a little higher and out of step.
    const depth = Math.min(9, 3 + w * .012);
    surface(i => wave[n - 1 - i] * .75 + Math.sin(i * .35 + 1) * .6, depth);
    close();
    c.fillStyle = paint(hue, 'far');
    c.fill();

    if (this.flow > .03) {
      // The stream: smooth on top, restless where it lands.
      const mx = x + this.mouth * w, wide = (3.2 + Math.min(5, w * .012)) * this.flow;
      const start = this.from ?? y - 60, steps = 14;
      const edge = side => k => {
        const f = k / steps, wobble = Math.sin(this.time * 21 - f * 9) * f * 1.3 + Math.sin(this.time * 33 + f * 14) * f * .8;
        return [mx + wobble + side * wide * (1.12 - f * .42), start + (top + 5 - start) * f];
      };
      c.beginPath();
      for (let k = 0; k <= steps; k++) c.lineTo(...edge(-1)(k));
      for (let k = steps; k >= 0; k--) c.lineTo(...edge(1)(k));
      c.closePath();
      c.fillStyle = paint(drink, 'body');
      c.fill();
      c.beginPath();
      for (let k = 0; k <= steps; k++) c.lineTo(edge(-.45)(k)[0], edge(-.45)(k)[1]);
      c.strokeStyle = paint(drink, 'line', .75);
      c.lineWidth = Math.max(1, wide * .3);
      c.stroke();
    }

    surface(i => wave[i], 0);
    close();
    const body = c.createLinearGradient(0, top, 0, bottom);
    body.addColorStop(0, paint(hue, 'top'));
    body.addColorStop(Math.min(1, 50 / Math.max(51, bottom - top)), paint(hue, 'body'));
    body.addColorStop(1, paint(hue, 'deep'));
    c.fillStyle = body;
    c.fill();

    c.lineWidth = 1.4;
    c.strokeStyle = paint(hue, 'line', .8);
    for (const b of this.bubbles) {
      c.beginPath();
      c.arc(x + b.x, bottom - b.y, b.r, 0, 7);
      c.stroke();
    }
    c.fillStyle = paint(drink, 'body');
    for (const d of this.drops) {
      c.beginPath();
      c.arc(x + d.x, bottom - d.y, d.r, 0, 7);
      c.fill();
    }
    surface(i => wave[i], 0);
    c.lineWidth = 2;
    c.strokeStyle = paint(hue, 'line', .9);
    c.stroke();
  }
}

/** A canvas that is as sharp as the screen, within reason. */
function fit(canvas, w, h) {
  const sharp = Math.min(devicePixelRatio || 1, 2);
  const [pw, ph] = [Math.round(w * sharp), Math.round(h * sharp)];
  if (canvas.width !== pw || canvas.height !== ph) [canvas.width, canvas.height] = [pw, ph];
  const c = canvas.getContext('2d');
  c.setTransform(sharp, 0, 0, sharp, 0, 0);
  c.clearRect(0, 0, w + 1, h + 1); // The bitmap may be a fraction larger than the box.
  c.lineCap = c.lineJoin = 'round';
  return c;
}

// ---- One loop for everything, asleep whenever all surfaces are flat ----

const bodies = new Set();
let running = false, last = 0;

function frame(now) {
  const dt = Math.min((now - last) / 1000, .034);
  last = now;
  drift();
  let busy = false;
  for (const b of bodies) busy = b.tick(dt) || busy;
  running = busy && !document.hidden;
  if (running) requestAnimationFrame(frame);
}

export function wake() {
  if (running || document.hidden) return;
  running = true;
  last = performance.now();
  requestAnimationFrame(frame);
}

// Moving the window on the desktop makes everything slosh.
let place = [0, 0];
function drift() {
  const now = [window.screenX, window.screenY], [dx, dy] = [now[0] - place[0], now[1] - place[1]];
  place = now;
  if (Math.abs(dx) + Math.abs(dy) > 0 && Math.abs(dx) + Math.abs(dy) < 600) for (const b of bodies) b.push(-dx, dy);
}
place = [window.screenX, window.screenY];
setInterval(() => (place[0] !== window.screenX || place[1] !== window.screenY) && wake(), 200);

for (const what of [calm, night]) what.addEventListener('change', wake);
document.addEventListener('visibilitychange', wake);

// ---- This device: the whole window is its glass ----

export class Sea {
  /** `dye` covers what is below the surface. */
  constructor(canvas, dye) {
    Object.assign(this, { canvas, dye });
    this.water = new Water(215, 0);
    this.rest = 0; // pixels of liquid when nothing happens
    this.full = null; // how full while something moves, 0 to 1
    bodies.add(this);
    addEventListener('resize', () => this.set({}));
    addEventListener('pointermove', e => {
      const fromSurface = Math.abs(innerHeight - e.clientY - this.water.level * innerHeight);
      if (fromSurface < 70 && Math.abs(e.movementX) + Math.abs(e.movementY) < 300) {
        this.water.poke(e.clientX, (-e.movementY * 3 - Math.abs(e.movementX) * 1.2) * (1 - fromSurface / 70), 26);
        wake();
      }
    }, { passive: true });
    let before = scrollY;
    addEventListener('scroll', () => {
      this.water.poke(innerWidth * Math.random(), (scrollY - before) * -.8, innerWidth * .2);
      before = scrollY;
      wake();
    }, { passive: true });
  }

  set({ rest = this.rest, full = this.full, hue }) {
    Object.assign(this, { rest, full });
    // The first drink is just there. Later ones blend in.
    if (hue !== undefined) this.water.drink = hue;
    if (!this.water.level) this.water.hue = this.water.drink;
    const lowest = Math.min(rest / innerHeight, 1);
    this.water.want = full === null ? lowest : lowest + (1.03 - lowest) * full;
    wake();
  }

  push(dx, dy) {
    this.water.slosh(dx * 1.6);
    this.water.poke(this.water.w * Math.random(), dy * 2, this.water.w * .2);
  }

  /** Something landed. */
  splash() {
    for (let i = 0; i < 5; i++) this.water.poke(this.water.w * Math.random(), -120 + 240 * Math.random(), 30 + 60 * Math.random());
    for (let i = 0; i < 24; i++) this.water.bubble(this.water.w * Math.random(), this.water.level * this.water.h * Math.random());
    wake();
  }

  tick(dt) {
    const w = innerWidth, h = innerHeight;
    this.water.size(w, h);
    const moving = this.water.want - this.water.level;
    if (Math.abs(moving) > .01) {
      this.water.poke(w * Math.random(), moving * 160 * (Math.random() - .3), 60);
      if (Math.random() < .35) this.water.bubble(w * Math.random(), this.water.level * h * Math.random());
    }
    this.water.step(dt);
    this.water.draw(fit(this.canvas, w, h), 0, 0);
    this.dye.style.transform = `translateY(${((1 - this.water.level) * h).toFixed(1)}px)`;
    // Warm drinks suit the warm wall as they are. The cooler the drink, the more it has to go.
    const grey = Math.min(.9, (1 - Math.cos((this.water.hue - 65) * Math.PI / 180)) * .6).toFixed(2);
    if (this.grey !== grey) this.dye.style.setProperty('--grey', this.grey = grey);
    return this.water.restless;
  }
}

// ---- Other devices: glasses on the counter ----

/** An outline that can open at the top, so something can be poured in. */
function outline(c, x, y, w, h, r, gap = 0, at = .5) {
  const middle = x + w * at;
  c.beginPath();
  c.moveTo(middle + gap, y);
  c.arcTo(x + w, y, x + w, y + h, r);
  c.arcTo(x + w, y + h, x, y + h, r);
  c.arcTo(x, y + h, x, y, r);
  c.arcTo(x, y, x + w, y, r);
  if (gap > .5) c.lineTo(middle - gap, y);
  else c.closePath();
}

/** Where a device keeps its liquid, inside its box. */
const SHAPES = {
  phone: (x, y, w, h) => ({ x, y, w, h, r: w * .19, mouth: .71 }),
  tablet: (x, y, w, h) => ({ x, y, w, h, r: w * .1, mouth: .66 }),
  laptop: (x, y, w, h) => ({ x: x + w * .09, y, w: w * .82, h: h * .885, r: w * .062, mouth: .64 }),
  desktop: (x, y, w, h) => ({ x, y, w, h: h * .8, r: w * .06, mouth: .64 }),
};

export class Shelf {
  constructor(canvas) {
    this.canvas = canvas;
    this.glasses = new Map();
    bodies.add(this);
    new ResizeObserver(wake).observe(canvas);
  }

  /** Puts out one glass per device. `at` is the element whose place it takes. */
  set(devices) {
    for (const id of this.glasses.keys()) if (!devices.some(d => d.id === id)) this.glasses.delete(id);
    for (const d of devices) {
      let g = this.glasses.get(d.id);
      if (!g) this.glasses.set(d.id, g = { water: new Water(d.hue, 0), open: 0 });
      Object.assign(g, d);
      if (d.pour === undefined) g.pour = 0;
      g.water.want = d.level;
      g.water.pour = g.pour;
      g.water.drink = d.tint ?? d.hue;
    }
    wake();
  }

  push(dx, dy) {
    for (const g of this.glasses.values()) {
      g.water.slosh(dx * 1.1);
      g.water.poke(g.water.w * Math.random(), dy, 20);
    }
  }

  touch(id, force = 60) {
    const water = this.glasses.get(id)?.water;
    water?.slosh((Math.random() < .5 ? -1 : 1) * force);
    wake();
  }

  tick(dt) {
    const home = this.canvas.getBoundingClientRect();
    if (!home.width) return false;
    const c = fit(this.canvas, home.width, home.height);
    let busy = false;
    const all = [...this.glasses.values()].filter(g => g.at?.isConnected).map(g => {
      const box = g.at.getBoundingClientRect(), wall = Math.max(5, Math.min(9, box.width * .045));
      const place = [box.left - home.left, box.top - home.top, box.width, box.height];
      const shape = (SHAPES[g.kind] ?? SHAPES.phone)(...place);
      const hold = { x: shape.x + wall, y: shape.y + wall, w: shape.w - wall * 2, h: shape.h - wall * 2, r: Math.max(5, shape.r - wall * .75) };
      g.water.size(hold.w, hold.h);
      g.water.mouth = (shape.w * shape.mouth - wall) / hold.w;
      g.water.from = shape.y - 70;
      g.open = toward(g.open, g.water.pour > 0 ? 1 : 0, 9, dt);
      g.water.step(dt);
      // Follow the element while the page moves it.
      busy ||= g.at.getAnimations().length > 0 || document.body.getAnimations().length > 0 || g.water.restless || Math.abs(g.open - (g.water.pour > 0 ? 1 : 0)) > .01;
      return { g, place, shape, hold, wall };
    });
    for (const one of all) this.shadow(c, one);
    for (const one of all) this.glass(c, one);
    return busy;
  }

  /** Low evening sun through a coloured drink. */
  shadow(c, { g, place: [, y, , h], shape, hold }) {
    const base = y + h, faint = g.on ? 1 : .4, level = hold.y + hold.h * (1 - g.water.level);
    c.save();
    // Lays the glass flat on the counter, leaning away from the light.
    c.transform(1, 0, -.78, -.3, .78 * base, 1.3 * base);
    outline(c, shape.x, shape.y, shape.w, shape.h, shape.r);
    const fade = (color, strong) => {
      const f = c.createLinearGradient(0, base, 0, y);
      f.addColorStop(0, color(strong));
      f.addColorStop(1, color(0));
      return f;
    };
    c.fillStyle = fade(ink, night.matches ? .05 : .1 * faint);
    c.fill();
    outline(c, hold.x, hold.y, hold.w, hold.h, hold.r);
    c.clip();
    c.fillStyle = fade(a => paint(g.water.hue, 'body', a), (night.matches ? .55 : .8) * faint);
    c.fillRect(hold.x, level, hold.w, hold.h);
    c.restore();
  }

  glass(c, { g, place: [x, y, w, h], shape, hold, wall }) {
    const line = Math.max(2.4, Math.min(3.6, w * .02)), strong = g.on ? 1 : .45;
    if (g.chosen) {
      c.fillStyle = paint(g.hue, 'deep');
      c.beginPath();
      c.roundRect(x - 13, y + h + 2, w + 26, 7, 4);
      c.fill();
    }
    outline(c, shape.x, shape.y, shape.w, shape.h, shape.r);
    c.fillStyle = night.matches ? 'rgb(255 244 224 / .055)' : 'rgb(255 255 255 / .55)';
    c.fill();

    c.save();
    c.beginPath();
    // The stream comes from above, so only the sides and the bottom hold the liquid in.
    c.rect(shape.x - 40, shape.y - 90, shape.w + 80, 90 + wall);
    c.roundRect(hold.x, hold.y, hold.w, hold.h, hold.r);
    c.clip();
    c.globalAlpha = g.on ? 1 : .6;
    g.water.draw(c, hold.x, hold.y);
    c.restore();

    // The window across the room, mirrored in the glass: two slanted bands of light.
    c.save();
    outline(c, shape.x, shape.y, shape.w, shape.h, shape.r);
    c.clip();
    c.fillStyle = `rgb(255 255 255 / ${night.matches ? .07 : .33})`;
    const lean = shape.h * .42, high = Math.min(shape.w, shape.h);
    c.beginPath();
    for (const [at, wide] of [[.5, .2], [.8, .06]]) {
      const left = shape.x + high * at;
      c.moveTo(left, shape.y);
      c.lineTo(left + high * wide, shape.y);
      c.lineTo(left + high * wide - lean, shape.y + shape.h);
      c.lineTo(left - lean, shape.y + shape.h);
      c.closePath();
    }
    c.fill();
    c.restore();

    c.strokeStyle = c.fillStyle = ink(strong);
    c.lineWidth = line;
    if (g.ghost) c.setLineDash([line * 2.4, line * 3]);
    outline(c, shape.x, shape.y, shape.w, shape.h, shape.r, g.open * Math.min(shape.w * .1, 15), shape.mouth);
    c.stroke();
    c.setLineDash([]);

    c.beginPath();
    if (g.kind === 'laptop') {
      const top = shape.y + shape.h + line * .5, tall = y + h - top;
      c.moveTo(x, top);
      c.lineTo(x + w, top);
      c.arcTo(x + w, y + h, x + w - tall, y + h, tall * .9);
      c.arcTo(x, y + h, x, top, tall * .9);
      c.closePath();
      c.fill();
    } else if (g.kind === 'desktop') {
      c.rect(x + w * .43, shape.y + shape.h, w * .14, h * .16);
      c.roundRect(x + w * .3, y + h - h * .045, w * .4, h * .045, h * .02);
      c.fill();
    } else if (g.kind === 'tablet') {
      c.arc(x + w / 2, y + wall + 7, 2.4, 0, 7);
      c.fill();
    } else if (!g.ghost) {
      c.roundRect(x + w * .36, y + wall + w * .055, w * .28, w * .078, w * .04);
      c.fill();
    }
  }
}
