import { Sea, Shelf, vivid, wake } from './liquid.js';

const $ = query => document.querySelector(query);
const el = (tag, props = {}, ...kids) => {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...kids.flat().filter(k => k || k === 0));
  return e;
};
/** Replaces what is in a box, leaving out everything that doesn't apply. */
const fill = (box, ...kids) => box.replaceChildren(...kids.flat(2).filter(k => k || k === 0));
const colour = (e, hue) => { e.style.setProperty('--hue', hue); e.style.setProperty('--vivid', vivid(hue).toFixed(2)); };
const sleep = ms => new Promise(r => setTimeout(r, ms));
const say = text => { $('#say').textContent = text; };

const PC = 'pc';
// Is the computer a Mac? The server writes this into the page.
const MAC = 'mac' in document.documentElement.dataset;
const onPC = ['127.0.0.1', 'localhost', '[::1]'].includes(location.hostname);
const iPad = navigator.maxTouchPoints > 1 && /Macintosh/.test(navigator.userAgent);
const iOS = iPad || /iPhone|iPad/.test(navigator.userAgent);
const phone = iOS || /Android/.test(navigator.userAgent);
const kind = iPad || /iPad|Android(?!.*Mobile)/.test(navigator.userAgent) ? 'tablet' : phone ? 'phone' : 'laptop';

const memory = {
  get: name => { try { return localStorage.getItem(name); } catch { return null; } },
  set: (name, value) => { try { value === null ? localStorage.removeItem(name) : localStorage.setItem(name, value); } catch { /* private browsing */ } },
};

let key = memory.get('key');
/** What the PC last told us: who is here and what moves. */
let view = null;
/** The device that gets what we send next. */
let to = memory.get('to');
/** Transfers this very page is uploading. */
const sending = new Map();

const sea = new Sea($('#sea'), $('#dye'));
const shelf = new Shelf($('#shelf canvas'));

// ---- Words ----

const size = n => {
  let unit = 0;
  while (n >= 999.5 && unit < 4) { n /= 1000; unit++; }
  return `${unit && n < 9.95 ? n.toFixed(1) : Math.round(n)} ${['bytes', 'KB', 'MB', 'GB', 'TB'][unit]}`;
};
const about = seconds => {
  if (seconds < 5) return 'a moment left';
  if (seconds < 55) return `${Math.ceil(seconds / 5) * 5} seconds left`;
  if (seconds < 3300) return `${Math.max(1, Math.round(seconds / 60))} min left`;
  return `${(seconds / 3600).toFixed(1)} hours left`;
};
const ago = at => {
  const minutes = (Date.now() - at) / 60000, day = new Date(at);
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${Math.floor(minutes)} min ago`;
  const time = day.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  if (day.toDateString() === new Date().toDateString()) return `at ${time}`;
  return `on ${day.toLocaleDateString([], { day: 'numeric', month: 'short' })} at ${time}`;
};
const base = name => name.split('/').pop();
const ending = name => /\.([^./]{1,5})$/.exec(name)?.[1].toLowerCase() ?? '';
const isPhoto = name => /^(jpe?g|png|gif|webp|avif|heic|heif|bmp)$/.test(ending(name));
const isVideo = name => /^(mp4|m4v|mov|webm)$/.test(ending(name));
const isSound = name => /^(mp3|m4a|aac|wav|ogg|opus|flac)$/.test(ending(name));

function title(t) {
  if (t.count === 1) return base(t.files[0].name);
  const photos = t.files.some(f => isPhoto(f.name)), videos = t.files.some(f => isVideo(f.name));
  const media = t.files.every(f => isPhoto(f.name) || isVideo(f.name));
  return `${t.count} ${!media ? 'files' : photos && videos ? 'photos and videos' : photos ? 'photos' : 'videos'}`;
}

const device = id => view.devices.find(d => d.id === id) ?? { id, name: 'a removed device', kind: 'phone', hue: 60, on: false };
const others = () => view.devices.filter(d => d.id !== view.me);
const target = () => others().find(d => d.id === to) ?? others().find(d => d.on) ?? others()[0];
/** Something for this device that it still has to save. */
const wants = t => t.to === view.me && t.count > 0 && (t.stage === 'waiting' || t.stage === 'moving');

const ICONS = {
  gear: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 7m-2.2 0a2.2 2.2 0 1 0 4.4 0a2.2 2.2 0 1 0-4.4 0M9 17m-2.2 0a2.2 2.2 0 1 0 4.4 0a2.2 2.2 0 1 0-4.4 0',
  up: 'M12 19V5M5.5 11.5 12 5l6.5 6.5',
  close: 'M6 6l12 12M18 6 6 18',
  plus: 'M12 5v14M5 12h14',
  back: 'M14.5 5 8 12l6.5 7',
  next: 'M9.5 5 16 12l-6.5 7',
};
const icon = name => {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg'), path = document.createElementNS(svg.namespaceURI, 'path');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  path.setAttribute('d', ICONS[name]);
  svg.append(path);
  return svg;
};
const button = (text, onclick, className = '') => el('button', { type: 'button', className, onclick }, text);
const round = (name, label, onclick) => el('button', { type: 'button', className: 'round', ariaLabel: label, onclick }, icon(name));

/** A QR code from rows of 0 and 1. Always dark on light: cameras expect that. */
function code(rows, label) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg'), path = document.createElementNS(svg.namespaceURI, 'path');
  const n = rows.length + 6;
  svg.setAttribute('viewBox', `0 0 ${n} ${n}`);
  svg.setAttribute('class', 'code');
  svg.setAttribute('role', 'img');
  svg.setAttribute('aria-label', label);
  path.setAttribute('d', rows.map((row, y) => [...row.matchAll(/1+/g)].map(m => `M${m.index + 3} ${y + 3}h${m[0].length}v1h-${m[0].length}z`).join('')).join(''));
  svg.append(path);
  return svg;
}

let hush;
function toast(text) {
  $('#toast').textContent = text;
  $('#toast').classList.add('on');
  say(text);
  clearTimeout(hush);
  hush = setTimeout(() => $('#toast').classList.remove('on'), 3800);
}

// ---- Talking to the PC ----

async function api(path, body, method = body === undefined ? 'GET' : 'POST') {
  const r = await fetch(`/api/${path}`, { method, headers: { 'x-key': key ?? '', 'content-type': 'application/json' }, body: JSON.stringify(body) });
  if (!r.ok) throw Object.assign(new Error(path), { status: r.status });
  return r.headers.get('content-type')?.includes('json') ? r.json() : null;
}

let events;
let missing;
function live() {
  events?.close();
  events = new EventSource(`/api/events?key=${key}`);
  events.addEventListener('state', e => {
    lost(false);
    const next = JSON.parse(e.data);
    // Brimful was updated while this page stayed open.
    if (view && view.version !== next.version) return location.reload();
    const before = view;
    view = next;
    draw(before);
  });
  events.addEventListener('progress', e => {
    const news = JSON.parse(e.data);
    for (const t of view?.transfers ?? []) if (news[t.id]) [t.moved, t.here] = news[t.id];
    pour();
  });
  events.onerror = () => {
    lost(true);
    if (events.readyState === EventSource.CLOSED) setTimeout(connect, 1200);
  };
}

/** Finds out why we are not connected, and does something about it. */
async function connect() {
  let hi;
  try {
    hi = await api('hello');
  } catch {
    lost(true);
    return setTimeout(connect, 1500);
  }
  lost(false);
  if (hi.me) return live();
  events?.close();
  key = view = null;
  memory.set('key', null);
  onPC ? strangeBrowser() : typeCode(memory.get('was') && 'This phone was removed from your PC. You can add it again.');
}

function lost(is) {
  clearTimeout(missing);
  const show = () => {
    $('#lost').textContent = !is ? '' : onPC ? 'Brimful was closed. Start it again to continue.' : 'Looking for your PC. Is it on, and on the same Wi-Fi?';
    $('#lost').hidden = !is;
    document.body.classList.toggle('lost', is);
  };
  is ? missing = setTimeout(show, 1500) : show();
}

// A sleeping phone can't receive anything, so say goodbye, and hello again on waking up.
document.addEventListener('visibilitychange', () => {
  if (!phone || !key) return;
  if (!document.hidden) live();
  else if (!sending.size) events?.close();
});

async function start() {
  const tag = location.hash.slice(1);
  history.replaceState(null, '', location.pathname);
  if (tag.startsWith('k=')) {
    key = tag.slice(2);
    memory.set('key', key);
  }
  const invite = tag && !tag.startsWith('k=') ? tag : null;
  const hi = await api('hello').catch(() => null);
  if (!hi) return connect();
  const answers = there => fetch(`${there}/api/hello`, { mode: 'no-cors', signal: AbortSignal.timeout?.(900) }).catch(() => null);
  // The PC's address can change, its name doesn't. Meet there if this phone understands names.
  if (!onPC && location.protocol === 'http:' && /^[\d.]+$/.test(location.hostname)) {
    const there = `http://${hi.host}:${location.port}`;
    if (await answers(there)) return location.replace(`${there}/#${hi.me ? `k=${key}` : tag}`);
  }
  // Who chose the private connection once gets it from then on, if the browser still accepts it.
  if (!isSecureContext && hi.me && hi.private && memory.get('private')) {
    const there = `https://${location.hostname}:${hi.private}`;
    if (await answers(there)) return location.replace(`${there}/#k=${key}`);
  }
  if (hi.me) return live();
  if (invite) {
    try {
      return await join(invite);
    } catch {
      return typeCode('That code was already used. Scan the new one, or type the six digits.');
    }
  }
  onPC ? strangeBrowser() : typeCode();
}

async function join(secret) {
  const name = { phone: iOS ? 'iPhone' : 'Android phone', tablet: iOS ? 'iPad' : 'Tablet', laptop: 'Laptop' }[kind];
  key = (await api('join', { secret, name, kind })).key;
  memory.set('key', key);
  memory.set('was', '1');
  glug(3);
  $('#welcome').replaceChildren();
  live();
}

/** Someone opened the PC's address by hand, in a browser that doesn't have the PC's key. */
function strangeBrowser() {
  $('#welcome').replaceChildren(el('h2', {}, 'Open Brimful from its icon.'), el('p', {}, `It sits ${MAC ? 'in the menu bar at the top of the screen' : 'next to the clock in the taskbar'}. This browser doesn’t know this PC yet.`));
}

function typeCode(message) {
  $('#dock').hidden = $('#gear').hidden = true;
  const input = el('input', { id: 'digits', inputMode: 'numeric', autocomplete: 'one-time-code', maxLength: 7, placeholder: '000 000', ariaLabel: 'Six digits' });
  const note = el('p', { role: 'status' }, message ?? 'They’re next to the square code in Brimful on your PC.');
  const shape = el('span', { className: 'shape' });
  const level = () => shelf.set([{ id: 'join', kind: 'laptop', hue: 215, on: true, at: shape, level: .1 + .15 * input.value.replace(/\D/g, '').length, pour: 0 }]);
  input.oninput = async () => {
    const digits = input.value.replace(/\D/g, '');
    input.value = digits.length > 3 ? `${digits.slice(0, 3)} ${digits.slice(3, 6)}` : digits;
    level();
    shelf.touch('join', 40);
    if (digits.length < 6) return;
    input.disabled = true;
    try {
      await join(digits);
    } catch (e) {
      input.disabled = false;
      input.value = '';
      note.textContent = e.status === 429 ? 'Too many tries. Scan the square code instead, or wait a minute.' : 'Those digits don’t match. Look again, they may have changed.';
      level();
      input.focus();
    }
  };
  $('#welcome').replaceChildren(el('h2', {}, 'Type the six digits on your PC.'), input, note);
  $('#glasses').replaceChildren(el('div', { className: 'glass laptop' }, shape));
  $('#feed').replaceChildren();
  document.body.className = 'joining';
  sea.set({ rest: 40, full: null, hue: 35 });
  settle();
  level();
}

// ---- Drawing ----

function draw(before) {
  const looks = document.body.classList, many = others().length;
  looks.remove('joining');
  const asking = !onPC && view.transfers.some(wants), empty = !view.transfers.length;
  for (const [name, on] of Object.entries({ pc: onPC, guest: !onPC, fresh: !many, many: many > 1, asking, empty })) looks.toggle(name, on);
  $('#gear').hidden = false;
  welcome();
  drawShelf();
  drawDock();
  drawFeed();
  pour();
  settle();
  refreshSheet();
  for (const t of view.transfers) {
    const old = before?.transfers.find(o => o.id === t.id);
    if (before && t.stage === 'done' && old?.stage !== 'done') celebrate(t);
    if (before && t.to === view.me && t.stage === 'waiting' && !old) knock(t);
  }
}

/** The first thing people see on the PC, until a phone has joined. */
function welcome() {
  const box = $('#welcome');
  if (!onPC || others().length) return box.replaceChildren();
  const { join, reachable, networks } = view;
  if (!reachable) {
    return box.replaceChildren(
      el('h2', {}, 'First, let phones in.'),
      el('p', {}, 'Windows will ask for permission, just this once. Only devices on your own network can connect, and only after scanning your code.'),
      button('Allow phones', allowPhones, 'big'),
    );
  }
  if (!join.url) {
    return fill(box,
      el('h2', {}, 'This PC isn’t on a network.'),
      el('p', {}, `Connect it to the Wi-Fi your phone uses.${MAC ? '' : ' No Wi-Fi around? This PC can make its own.'}`),
      !MAC && button('Make a Wi-Fi for my phone', e => directLink(true, e.target), 'big'),
    );
  }
  fill(box,
    el('h2', {}, 'Point your phone’s camera here.'),
    el('p', {}, 'Brimful opens in its browser. No app, no account, and nothing leaves your network.'),
    byHand(join, networks),
  );
}

const byHand = (join, networks) => [
  el('p', { className: 'byhand' }, 'No camera? Open ', el('b', {}, join.url.replace('http://', '')), ' and type ', el('b', {}, `${join.code.slice(0, 3)} ${join.code.slice(3)}`)),
  networks.length > 1 && !view.link && el('p', { className: 'networks' }, 'Phone is on ', networks.map(n =>
    el('button', { type: 'button', className: n.on ? 'chip on' : 'chip', ariaPressed: n.on, onclick: () => api('pc/network', { name: n.name }) }, n.name))),
];

async function allowPhones(e) {
  e.target.disabled = true;
  const { ok } = await api('pc/phones', {}).catch(() => ({}));
  e.target.disabled = false;
  if (!ok) toast('Windows didn’t allow it. Phones can’t connect until it does.');
}

async function directLink(on, control) {
  if (control) control.disabled = true;
  const { why } = await api('pc/link', { on }).catch(() => ({ why: '' }));
  if (control) control.disabled = false;
  if (why !== undefined) toast(why || 'Windows couldn’t start its Wi-Fi. Is Wi-Fi switched on?');
}

/** Keeps one element per item, so nothing flickers and keyboard focus survives. */
function list(parent, items, make, update) {
  const old = new Map([...parent.children].map(e => [e.dataset.id, e]));
  items.forEach((item, n) => {
    let e = old.get(item.id);
    old.delete(item.id);
    if (!e) {
      e = make(item);
      e.dataset.id = item.id;
    }
    update(e, item);
    if (parent.children[n] !== e) parent.insertBefore(e, parent.children[n] ?? null);
  });
  for (const e of old.values()) e.remove();
}

const JOIN = { id: 'join', kind: 'phone', hue: 35 };

function drawShelf() {
  const glasses = others();
  const alone = !glasses.length;
  if (onPC && (alone || view.reachable)) glasses.push(JOIN);
  list($('#glasses'), glasses, d => {
    const b = el('button', { type: 'button', onclick: () => d.id === JOIN.id ? addPhone() : pick(d.id) },
      el('span', { className: 'shape' }, el('b', { className: 'much' })),
      el('span', { className: 'name' }), el('span', { className: 'mood' }));
    b.onpointerenter = () => shelf.touch(d.id, 34);
    return b;
  }, (e, d) => {
    if (d.id === JOIN.id) {
      const qr = alone && view.reachable && view.join.qr;
      e.className = `glass phone ${alone ? 'invite' : 'add'}`;
      e.disabled = alone;
      e.ariaLabel = alone ? 'Your code' : 'Add a phone';
      e.firstChild.replaceChildren(qr ? code(qr, 'Square code for your phone’s camera') : alone ? '' : icon('plus'));
      e.children[1].textContent = alone ? '' : 'Add a phone';
      return;
    }
    e.className = `glass ${d.kind}${d.on ? '' : ' away'}`;
    const chosen = d.id === target().id;
    e.ariaLabel = `${d.name}${d.on ? '' : ', asleep'}. ${chosen ? 'Send files' : 'Choose'}`;
    e.ariaPressed = others().length > 1 ? chosen : null;
    e.children[1].textContent = d.name;
  });
}

/** Files from Explorer are on their way to the only phone. */
let handing = null;

function drawDock() {
  const who = target();
  const held = view.heldCount ?? 0;
  $('#dock').hidden = !who;
  if (!who) return;
  $('#words').placeholder = others().length > 1 ? `Write to ${who.name}` : phone ? 'Or type something' : 'Type or paste something, or drop files anywhere';
  $('#held').hidden = !held;
  // Files from Explorer's "Send to" menu. With one phone around there is nothing to ask.
  if (held && others().length === 1) {
    $('#held').hidden = true;
    if (!handing) handing = give(who.id, [], { held: true }).finally(() => { handing = null; });
  } else if (held) {
    $('#held').replaceChildren(`${held === 1 ? base(view.held[0].name) : `${held} files`} from ${MAC ? 'Finder' : 'Explorer'}. Click who should get ${held === 1 ? 'it' : 'them'}.`, button('Never mind', () => api('pc/release', {}), 'text'));
  }
}

/** Fits the background to the counter, and the liquid to the buttons that float in it. */
function settle() {
  const shape = $('#glasses .shape');
  let line = shape?.offsetHeight ?? 0;
  for (let e = shape; e; e = e.offsetParent) line += e.offsetTop;
  $('#wall').style.height = `${line}px`;
  const dock = $('#dock');
  const deep = dock.hidden ? innerHeight * .11 : dock.offsetHeight + 14;
  if (view) sea.set({ rest: deep });
}
document.addEventListener('transitionrun', wake);
for (const part of ['header', '#bar', '#dock']) new ResizeObserver(settle).observe($(part));

// ---- Sent and received ----

const pace = new Map();

/** How far a transfer is, from where we stand. */
function progress(t) {
  const upload = t.from === view.me && t.here < t.total;
  const done = upload ? t.here : t.moved;
  const now = performance.now(), track = pace.get(t.id) ?? [];
  if (track.at(-1)?.[1] !== done) track.push([now, done]);
  while (track.length > 2 && now - track[0][0] > 2500) track.shift();
  pace.set(t.id, track);
  const [first, last] = [track[0], track.at(-1)], time = last[0] - first[0];
  // Did anything move lately? Something seen for the first time only counts if it is just starting.
  const alive = !sending.get(t.id)?.trouble && now - last[0] < 2000 && (track.length > 1 || !done);
  const speed = alive && time > 200 ? Math.max(0, (last[1] - first[1]) / time * 1000) : 0;
  return { upload, done, part: t.total ? done / t.total : 1, speed, alive };
}

const quick = speed => speed ? `${size(speed)}/s` : '';

function status(t) {
  const { upload, part, speed, done, alive } = progress(t);
  const mine = t.from === view.me, them = device(mine ? t.to : t.from);
  const pct = `${Math.floor(part * 100)}%`;
  const rate = [pct, quick(speed), speed && about((t.total - done) / speed)].filter(Boolean).join(' · ');
  if (t.stage === 'stopped') {
    return { full: 'Stopped. The disk of the PC is full.', disk: 'Stopped. The PC couldn’t write the files.', closed: 'Stopped, because Brimful was closed on the PC.' }[t.problem] ?? 'Stopped';
  }
  if (t.stage === 'done') {
    const fast = t.ms > 0 && t.total > 5e6 ? ` · ${size(t.total / t.ms * 1000)}/s` : '';
    return `${t.total ? size(t.total) + fast + ' · ' : ''}${ago(t.at)}`;
  }
  if (upload) {
    if (!sending.has(t.id)) return alive ? `Sending in another tab · ${rate}` : `Interrupted at ${pct}. Choose the same files again to go on.`;
    return `${sending.get(t.id).trouble ? 'Reconnecting' : 'Sending'} · ${rate}`;
  }
  if (mine) return t.stage === 'moving' ? alive ? `${them.name} is saving it · ${rate}` : `${them.name} has ${pct} of it` : them.on ? `Ready on ${them.name}` : `Waits for ${them.name} to open Brimful`;
  if (onPC) return !them.on && !alive ? `Paused at ${pct}. Open Brimful on ${them.name} to go on.` : `Arriving · ${rate}`;
  if (t.stage === 'moving') return alive ? `Saving · ${rate}` : `${pct} of ${size(t.total)} saved`;
  return t.here < t.total ? `On its way · ${Math.floor(t.here / t.total * 100)}%` : size(t.total);
}

function drawFeed() {
  // On phones, what needs a tap comes first.
  list($('#feed'), onPC ? view.transfers : [...view.transfers].sort((a, b) => wants(b) - wants(a)), () => el('article', {}), (row, t) => {
    const live = t.stage === 'moving' || t.stage === 'waiting';
    // Rebuild only when something other than progress changed.
    const sign = JSON.stringify({ ...t, moved: 0, here: t.here === t.total, live: sending.has(t.id), who: device(t.from), got: grabbed.has(t.id) });
    if (row.sign !== sign) {
      row.sign = sign;
      fillRow(row, t, live);
    }
    row.querySelector('.now').textContent = status(t);
  });
  $('#hint').hidden = view.transfers.length > 0 || !others().length;
  $('#clear').hidden = !onPC || !view.transfers.some(t => t.stage === 'done' || t.stage === 'stopped');
}

function fillRow(row, t, live) {
  const mine = t.from === view.me, them = device(mine ? t.to : t.from);
  row.className = [t.stage, mine ? 'out' : 'in', t.text !== null ? 'words' : ''].join(' ');
  colour(row, device(t.from).hue);
  const tiles = t.files.slice(0, t.count === 1 ? 1 : 8);
  const more = t.count - tiles.length;
  fill(row,
    el('div', { className: 'head' },
      el('p', { className: 'who' }, mine ? 'To ' : 'From ', el('b', {}, them.name)),
      t.text !== null && el('p', { className: 'text' }, linked(t.text)),
      t.count > 0 && el('h3', {}, title(t)),
      el('p', { className: 'now' })),
    el('div', { className: 'acts' }, actions(t, live, mine)),
    t.stage === 'moving' || sending.has(t.id) ? el('div', { className: 'tube', ariaHidden: 'true' }, el('i')) : '',
    t.count > 0 && el('div', { className: t.count === 1 ? 'tiles one' : 'tiles' }, tiles.map((f, n) => tile(t, f, n, row)), more > 0 && el('span', { className: 'more' }, `+${more}`)),
  );
}

function linked(text) {
  return text.split(/(https?:\/\/[^\s<>"]+)/).map((part, n) => n % 2 ? el('a', { href: part, target: '_blank', rel: 'noopener noreferrer' }, part) : part);
}

function actions(t, live, mine) {
  const them = device(mine ? t.to : t.from);
  const acts = [];
  if (t.text !== null) acts.push(button('Copy', () => copy(t.text), mine || t.count ? '' : 'solid'));
  const here = t.files.filter(f => f.here);
  if (!mine && t.count) {
    if (onPC && t.stage === 'done' && here.length) {
      if (t.count === 1) acts.push(button('Open', () => pcDo('open', here[0]), 'solid'));
      acts.push(button(t.count === 1 ? 'Show in folder' : 'Open folder', () => pcDo('show', here[0]), t.count === 1 ? '' : 'solid'));
    } else if (!onPC && t.stage !== 'stopped' && here.length) {
      const label = grabbed.has(t.id) ? 'Save now' : t.stage === 'done' ? 'Save again' : t.stage === 'moving' ? 'Save' : t.count === 1 ? 'Save' : `Save all ${t.count}`;
      if (t.count === 1 || t.zip) acts.push(button(label, () => save(t), t.stage === 'done' ? '' : 'solid'));
    }
  }
  if (mine && live && t.here < t.total && !sending.has(t.id)) acts.push(button('Choose files', () => offer(t.to), 'solid'));
  if (live) acts.push(button(mine ? t.here < t.total && sending.has(t.id) ? 'Stop' : 'Take back' : t.stage === 'waiting' ? 'No thanks' : 'Stop', () => api(`stop/${t.id}`, {}), 'text'));
  if (mine && t.stage === 'done' && !them.on && t.to !== PC && !t.count) acts.push(el('span', { className: 'soft' }, 'Shows when they open Brimful'));
  return acts;
}

function tile(t, f, n, row) {
  const name = base(f.name);
  const picture = f.thumb ? `/t/${f.id}` : f.here && isPhoto(name) && !/hei[cf]$/i.test(name) && f.size < 25e6 && t.stage !== 'moving' && t.here === t.total ? `/f/${f.id}?view` : '';
  let b = [...row.querySelectorAll('.tile')].find(e => e.dataset.id === f.id && e.dataset.picture === picture);
  if (!b) {
    const leaf = () => el('span', { className: 'leaf' }, ending(name) || 'file');
    const face = picture ? el('img', { src: picture, alt: '', loading: 'lazy', decoding: 'async', draggable: false }) : leaf();
    if (picture) face.onerror = () => face.replaceWith(leaf());
    b = el('button', { type: 'button', className: `tile${isVideo(name) ? ' film' : ''}`, title: name, ariaLabel: `Look at ${name}`, onclick: () => look(t.id, n) }, face);
    Object.assign(b.dataset, { id: f.id, picture });
    b.ondragstart = e => {
      dragged = true;
      e.dataTransfer.setData('DownloadURL', `application/octet-stream:${name}:${location.origin}/f/${f.id}?view`);
      e.dataTransfer.effectAllowed = 'copy';
    };
    b.ondragend = () => { dragged = false; };
  }
  // Dragging a tile out of the page drops the real file.
  b.draggable = onPC && f.here;
  return b;
}

const pcDo = (what, f) => api(`pc/${what}`, { id: f.id }).catch(() => toast('That file was moved or deleted.'));

async function copy(text) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    // Plain pages may not use the clipboard directly, but may copy a selection.
    const area = el('textarea', { value: text, readOnly: true, className: 'unseen' });
    ($('dialog[open]') ?? document.body).append(area);
    area.select();
    area.setSelectionRange(0, text.length);
    document.execCommand('copy');
    area.remove();
  }
  toast('Copied');
}

// ---- The picture: who pours into whom ----

/** Devices whose glass is full to the brim for a moment. */
const brims = new Map();

function pour() {
  if (!view) return;
  const busy = view.transfers.filter(t => t.stage === 'moving' && (t.from === view.me ? sending.has(t.id) || t.here === t.total : true) || sending.has(t.id));
  const share = (list, field) => {
    const total = list.reduce((sum, t) => sum + t.total, 0);
    return total ? list.reduce((sum, t) => sum + t[field], 0) / total : 1;
  };
  const now = performance.now();
  shelf.set([...$('#glasses').children].map(e => {
    const d = e.dataset.id === JOIN.id ? { ...JOIN, on: true, ghost: others().length > 0 } : device(e.dataset.id);
    const glass = { ...d, at: e.firstChild, level: d.id === JOIN.id ? d.ghost ? 0 : .2 : d.on ? .3 : .12, chosen: others().length > 1 && target()?.id === d.id };
    const inflow = busy.filter(t => t.to === d.id), outflow = busy.filter(t => t.from === d.id);
    const much = e.querySelector('.much'), mood = e.querySelector('.mood');
    let words = d.id === JOIN.id ? '' : d.on ? '' : 'asleep', big = '';
    if (inflow.length) {
      const all = inflow.map(progress), part = all.reduce((s, p) => s + p.done, 0) / Math.max(1, inflow.reduce((s, t) => s + t.total, 0));
      const speed = all.reduce((s, p) => s + p.speed, 0), left = inflow.reduce((s, t, n) => s + t.total - all[n].done, 0);
      Object.assign(glass, { level: .04 + .9 * part, tint: device(view.me).hue, pour: all.some(p => p.alive) ? 1 : 0 });
      big = `${Math.floor(part * 100)}%`;
      words = [quick(speed), speed && about(left / speed)].filter(Boolean).join(' · ');
    } else if (outflow.length) {
      glass.level = .9 * (1 - share(outflow, 'here')) + .04;
      const speed = outflow.map(progress).reduce((s, p) => s + p.speed, 0);
      words = [`pouring`, quick(speed)].filter(Boolean).join(' · ');
    } else if (brims.get(d.id) > now) {
      Object.assign(glass, { level: 1.02, tint: device(view.me).hue });
      words = 'got it';
    }
    if (much && much.textContent !== big) much.textContent = big;
    if (mood.textContent !== words) mood.textContent = words;
    return glass;
  }));

  const inflow = busy.filter(t => t.to === view.me), outflow = busy.filter(t => sending.has(t.id));
  const own = device(view.me).hue;
  if (inflow.length) sea.set({ full: share(inflow, 'moved'), hue: device(inflow[0].from).hue });
  else if (brims.get(view.me) > now) sea.set({ full: 1, hue: brims.hue });
  else if (outflow.length) sea.set({ full: 1 - share(outflow, 'here'), hue: own });
  else sea.set({ full: null, hue: own });

  for (const row of $('#feed').children) {
    const t = view.transfers.find(t => t.id === row.dataset.id);
    if (!t || t.stage === 'done' || t.stage === 'stopped') continue;
    const now = row.querySelector('.now'), words = status(t), fill = row.querySelector('.tube i');
    if (now && now.textContent !== words) now.textContent = words;
    if (fill) fill.style.width = `${progress(t).part * 100}%`;
  }
  document.body.classList.toggle('moving', busy.some(t => progress(t).alive));
}

function brim(id, hue) {
  brims.set(id, performance.now() + 1150);
  brims.hue = hue;
  pour();
  setTimeout(pour, 1200);
}

function celebrate(t) {
  const mine = t.from === view.me;
  if (mine) {
    if (t.count) brim(t.to);
    say(`${device(t.to).name} has ${t.count ? title(t) : 'your message'}`);
    if (t.count) glug(3);
  } else {
    if (t.count) brim(view.me, device(t.from).hue);
    sea.splash();
    say(`${t.count ? title(t) : 'A message'} from ${device(t.from).name}`);
    glug(t.count > 1 ? 5 : 3);
  }
}

/** Something waits for us. */
function knock(t) {
  sea.splash();
  glug(2);
  say(`${device(t.from).name} sent ${t.count ? title(t) : 'a message'}`);
}

// ---- Sound ----

let audio;
addEventListener('pointerdown', () => {
  // Phones only allow sound after a touch.
  try {
    audio ??= new (window.AudioContext ?? window.webkitAudioContext)();
    audio.resume();
  } catch { /* no sound then */ }
}, { passive: true });

/** Bubbles in a bottle neck: short notes that slide upwards. */
function glug(times) {
  if (!audio || audio.state !== 'running' || memory.get('quiet')) return;
  for (let i = 0; i < times; i++) {
    const at = audio.currentTime + .02 + i * .105 + Math.random() * .02, pitch = 210 + i * 46 + Math.random() * 30;
    const note = audio.createOscillator(), loud = audio.createGain();
    note.frequency.setValueAtTime(pitch, at);
    note.frequency.exponentialRampToValueAtTime(pitch * 2.3, at + .085);
    loud.gain.setValueAtTime(.0001, at);
    loud.gain.exponentialRampToValueAtTime(.17, at + .014);
    loud.gain.exponentialRampToValueAtTime(.0001, at + .125);
    note.connect(loud).connect(audio.destination);
    note.start(at);
    note.stop(at + .14);
  }
}

// ---- Sending ----

/** A click on a glass: the first chooses it, the next opens the file picker. */
function pick(id) {
  if (id === target().id || view.heldCount) return offer(id);
  choose(id);
  shelf.touch(id);
}

function choose(id) {
  to = id;
  memory.set('to', id);
  drawShelf();
  drawDock();
  pour();
}

/** Since when a phone's file picker is open. */
let choosing = 0;

/** Opens the file picker for a device, or hands it what Explorer gave us. */
function offer(id) {
  choose(id);
  if (view.heldCount) return give(id, [], { held: true });
  if (phone) choosing = Date.now();
  stayAwake();
  $('#pick').value = '';
  $('#pick').click();
}

function chosen() {
  const waited = choosing && Date.now() - choosing;
  choosing = 0;
  stayAwake();
  return waited;
}

$('#files').onclick = () => offer(target().id);
$('#pick').onchange = e => {
  chosen();
  $('#sheet').close();
  if (target()) give(target().id, [...e.target.files]);
};
// Whoever gives up after a while was probably waiting for a video.
$('#pick').oncancel = () => {
  if (chosen() > 15000 && iOS && !memory.get('films') && !$('dialog[open]')) aboutVideos('Was that a video?');
};
// Older browsers don't say when the picker was closed without choosing. But while it is open, nobody touches the page.
addEventListener('pointerdown', () => { if (choosing) chosen(); });

/** iPhones convert what they take out of the photo library, without a sign of life. A page can't stop that, but people can. */
function aboutVideos(heading = 'Send a video') {
  memory.set('films', '1');
  openSheet(heading, () => [
    el('p', {}, `Your ${iPad ? 'iPad' : 'iPhone'} converts videos before Safari gets them. That can take minutes, and nothing shows that it’s working. Skip it like this:`),
    el('ol', {},
      el('li', {}, 'Tap the button below, then “Photo Library”.'),
      el('li', {}, 'There, tap “Options” or “···”, and ', el('strong', {}, 'set “Format” to “Current”'), '.'),
      el('li', {}, 'Pick the video, and tap ✓ just once.')),
    button('Choose the video', () => offer(target().id), 'solid'),
    el('p', { className: 'soft' }, 'It arrives exactly as filmed. Photos sent with “Current” are HEIC files. For JPEGs, set it back to “Automatic”.'),
    el('h3', {}, 'Still stuck?'),
    el('p', {}, 'A video that is only in iCloud has to be downloaded first. And if you can’t find “Format”: in Photos, tap Share, then “Save to Files”. Here, pick it under “Choose Files”.'),
    el('h3', {}, 'Never convert again'),
    el('p', {}, 'In Settings › Camera › Formats, choose “Most Compatible”. Any PC can play what you film from then on.'),
  ]);
}
$('#films').hidden = !iOS;
$('#films').onclick = () => aboutVideos();

async function give(id, files, extra = {}) {
  if (!files.length && !extra.text && !extra.held) return;
  let ticket;
  try {
    ticket = await api('send', {
      to: id,
      ...extra,
      // iPhones often call a photo as old as the moment it was picked. Better no date than a wrong one:
      // picking the same photos again must look the same, to continue after an interruption.
      files: files.map(f => ({ name: f.path ?? f.name, size: f.size, modified: iOS && Date.now() - f.lastModified < 6e5 ? 0 : f.lastModified })),
    });
  } catch (e) {
    return toast({ 507: 'There isn’t enough room on the PC’s disk for that.', 404: 'That device is gone.' }[e.status] ?? 'That didn’t work. Is the PC still on?');
  }
  if (files.some(f => f.size)) {
    push(ticket, files);
    previews(ticket.items.slice(-files.length), files);
  }
}

const PIECE = 8 << 20;
const LANES = 4;

/** Uploads files as one long stream, cut into pieces that travel side by side. Survives a lost
 *  connection or a sleeping phone: it asks what arrived, and sends the rest. */
async function push({ id, arrived }, files) {
  if (sending.has(id)) return;
  const me = { trouble: false };
  sending.set(id, me);
  stayAwake();
  let total = 0;
  const table = files.map(file => ({ file, from: total, to: total += file.size }));
  const cut = (from, to) => new Blob(table.filter(f => f.to > from && f.from < to).map(f => f.file.slice(Math.max(0, from - f.from), Math.min(f.file.size, to - f.from))));
  const left = got => {
    const gaps = [];
    let at = 0;
    for (const [from, to] of [...got, [total, total]]) {
      for (; at < from; at = Math.min(from, at + PIECE)) gaps.push([at, Math.min(from, at + PIECE)]);
      at = Math.max(at, to);
    }
    return gaps;
  };
  let wait = 250;
  for (let gaps = left(arrived); gaps.length;) {
    const off = new AbortController();
    const lane = async () => {
      for (let gap; gap = gaps.shift();) {
        const r = await fetch(`/api/up/${id}?at=${gap[0]}`, { method: 'PUT', headers: { 'x-key': key }, body: cut(...gap), signal: off.signal });
        if (!r.ok) throw r.status;
        [wait, me.trouble] = [250, false];
      }
    };
    try {
      await Promise.all(Array.from({ length: LANES }, lane));
    } catch {
      off.abort();
      me.trouble = true;
    }
    try {
      const r = await fetch(`/api/up/${id}`, { headers: { 'x-key': key } });
      if ([401, 404, 410].includes(r.status)) break; // Stopped by someone.
      gaps = left(await r.json());
    } catch {
      gaps = [[0, 0]]; // No answer. An empty piece finds out when the PC is back.
      me.trouble = true;
    }
    if (me.trouble) {
      await sleep(wait);
      wait = Math.min(wait * 2, 4000);
    }
  }
  sending.delete(id);
  stayAwake();
  if (view) draw(view);
}

/** Small pictures made here, so they show before the files arrive, even for formats the other side can't open. */
async function previews(ids, files) {
  for (const [n, file] of files.slice(0, 24).entries()) {
    if (!isPhoto(file.name) && !isVideo(file.name)) continue;
    const jpeg = await Promise.race([shrink(file), sleep(6000)]).catch(() => null);
    // Without an answer, try again for a minute. A PC can't open HEIC photos, so this may be all it can show.
    for (let wait = 1000; jpeg && wait < 6e4; wait *= 2) {
      if (await fetch(`/api/thumb/${ids[n]}`, { method: 'PUT', headers: { 'x-key': key }, body: jpeg }).catch(() => null)) break;
      await sleep(wait);
    }
  }
}

async function shrink(file) {
  const url = URL.createObjectURL(file);
  try {
    let source, w, h;
    if (isVideo(file.name)) {
      source = el('video', { muted: true, playsInline: true, preload: 'auto', src: `${url}#t=0.1` });
      await new Promise((ok, no) => { source.onloadeddata = ok; source.onerror = no; source.load(); });
      [w, h] = [source.videoWidth, source.videoHeight];
    } else {
      source = new Image();
      await new Promise((ok, no) => { source.onload = ok; source.onerror = no; source.src = url; });
      // Safari may refuse to decode a large photo ahead of time. Drawing it works anyway.
      await source.decode().catch(() => {});
      [w, h] = [source.naturalWidth, source.naturalHeight];
    }
    const scale = Math.min(1, 420 / Math.min(w, h), 900 / Math.max(w, h));
    const canvas = el('canvas', { width: Math.round(w * scale), height: Math.round(h * scale) });
    const c = canvas.getContext('2d');
    c.fillStyle = '#fff';
    // A video's data can arrive before its first picture does. Drawn too early, the preview stays white, so look and try again.
    for (let n = 0; n < 9; n++) {
      c.fillRect(0, 0, canvas.width, canvas.height);
      c.drawImage(source, 0, 0, canvas.width, canvas.height);
      if (!isVideo(file.name) || c.getImageData(0, 0, canvas.width, canvas.height).data.some(v => v < 250)) break;
      await sleep(250);
    }
    return await new Promise(r => canvas.toBlob(r, 'image/jpeg', .78));
  } finally {
    URL.revokeObjectURL(url);
  }
}

/** Keeps the phone's screen on while files are chosen or sent. A sleeping phone stops sending, and stops converting videos. */
const stayAwake = (() => {
  // Plain pages can't ask for this. But Safari keeps the screen on while a video with sound plays, so play a silent one.
  const film = el('video', { src: 'awake.mp4', playsInline: true, preload: 'auto', title: 'Brimful' });
  let lock;
  film.ontimeupdate = () => { if (film.currentTime > 8) film.currentTime = .5; };
  const busy = () => choosing > 0 || sending.size > 0;
  const hold = () => {
    if (navigator.wakeLock) lock ??= navigator.wakeLock.request('screen').catch(() => null);
    else if (phone) film.play().catch(() => {});
  };
  // Mix with music instead of stopping it.
  try { if (navigator.audioSession) navigator.audioSession.type = 'ambient'; } catch { /* old Safari */ }
  document.addEventListener('visibilitychange', () => { if (busy() && !document.hidden) { lock = null; hold(); } });
  return () => {
    if (busy()) return hold();
    lock?.then(l => l?.release());
    lock = null;
    film.pause();
  };
})();

// Text and links.
const words = $('#words');
const grow = () => { words.style.height = 'auto'; words.style.height = `${Math.min(words.scrollHeight, 160)}px`; };
words.oninput = grow;
words.onkeydown = e => {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    $('#write').requestSubmit();
  }
};
$('#write').onsubmit = async e => {
  e.preventDefault();
  const text = words.value.trim(), who = target();
  if (!text || !who) return words.focus();
  words.value = '';
  grow();
  await give(who.id, [], { text });
};
addEventListener('paste', e => {
  const files = [...e.clipboardData.files];
  if (!view || !target() || $('dialog[open]')) return;
  if (files.length) {
    e.preventDefault();
    give(target().id, files);
  } else if (document.activeElement !== words) {
    words.focus();
  }
});

// Dropping files and folders, on a glass or anywhere.
let dragged = false;
let hovering = 0;
const glassAt = e => e.target.closest?.('.glass')?.dataset.id;
addEventListener('dragenter', e => {
  if (dragged || !e.dataTransfer?.types.includes('Files')) return;
  hovering++;
  document.body.classList.add('dropping');
});
addEventListener('dragleave', () => {
  if (hovering && !--hovering) document.body.classList.remove('dropping');
});
addEventListener('dragover', e => {
  if (dragged) return;
  e.preventDefault();
  const id = glassAt(e);
  for (const g of $('#glasses').children) g.classList.toggle('under', g.dataset.id === id && id !== JOIN.id);
});
addEventListener('drop', async e => {
  if (dragged) return;
  e.preventDefault();
  hovering = 0;
  document.body.classList.remove('dropping');
  for (const g of $('#glasses').children) g.classList.remove('under');
  if (!view) return;
  const id = [glassAt(e)].find(id => id && id !== JOIN.id) ?? target()?.id;
  if (!id) return toast('Add a phone first, then drop files here.');
  // Entries must be taken before the first pause: the list is emptied afterwards.
  const entries = [...e.dataTransfer.items].map(i => i.webkitGetAsEntry?.()).filter(Boolean);
  const loose = [...e.dataTransfer.files];
  const files = entries.length ? (await Promise.all(entries.map(e => walk(e)))).flat() : loose;
  if (files.length) give(id, files);
});

async function walk(entry, folder = '') {
  if (entry.isFile) {
    const file = await new Promise((ok, no) => entry.file(ok, no)).catch(() => null);
    if (file && folder) file.path = folder + file.name;
    return file ? [file] : [];
  }
  const reader = entry.createReader(), all = [];
  // Lists come in batches of 100 until an empty one.
  for (let some; (some = await new Promise((ok, no) => reader.readEntries(ok, no)).catch(() => [])).length;) all.push(...some);
  return (await Promise.all(all.map(e => walk(e, `${folder}${entry.name}/`)))).flat();
}

// ---- Saving on phones ----

/** Files fetched and ready for the share sheet. */
const grabbed = new Map();
const canShare = isSecureContext && phone && navigator.canShare?.({ files: [new File([''], 'a.txt', { type: 'text/plain' })] });

const download = url => {
  const a = el('a', { href: url, download: '' });
  document.body.append(a);
  a.click();
  a.remove();
};

const goPrivate = () => {
  memory.set('private', '1');
  location.href = `https://${location.hostname}:${view.private}/#k=${key}`;
};

/** Asked once, when it matters: Safari only lets private pages save to Photos. */
function askPhotos(proceed) {
  openSheet('Straight into Photos?', () => [
    el('p', {}, 'Safari can do that, but only over a private connection. Your PC made its own certificate for it, which Safari doesn’t know, so it warns you once.'),
    el('p', {}, 'Tap ', el('b', {}, 'Show Details'), ', then ', el('b', {}, 'visit this website'), '. After that, saving goes right into Photos.'),
    el('div', { className: 'acts' }, button('Switch', goPrivate, 'solid'), button('No, just download', () => {
      memory.set('plain', '1');
      $('#sheet').close();
      proceed();
    }, 'text')),
  ]);
}

/** With a private connection, phones can save straight to Photos. Otherwise files go to Downloads. */
async function save(t) {
  if (iOS && !isSecureContext && view.private && !memory.get('plain') && t.files.some(f => isPhoto(f.name) || isVideo(f.name))) return askPhotos(() => save(t));
  if (!canShare || t.total > 1.5e9 || t.count > t.files.length) return download(t.count === 1 ? `/f/${t.files[0].id}?save` : `/z/${t.id}`);
  try {
    if (!grabbed.has(t.id)) {
      const files = [];
      for (const f of t.files) {
        const blob = await (await fetch(`/f/${f.id}`)).blob();
        files.push(new File([blob], base(f.name), { type: blob.type }));
      }
      grabbed.set(t.id, files);
    }
    await navigator.share({ files: grabbed.get(t.id) });
    grabbed.delete(t.id);
  } catch (e) {
    // The share sheet needs a fresh touch if fetching took a while.
    if (e.name === 'NotAllowedError') toast('Ready. Tap “Save now”.');
    else if (e.name !== 'AbortError') toast('That didn’t work. Try again.');
  }
  drawFeed();
}

/** One picture at a time, as large as the screen allows. */
function look(id, n) {
  const t = view.transfers.find(t => t.id === id), f = t?.files[n];
  if (!f) return;
  const name = base(f.name), box = $('#look'), src = `/f/${f.id}`;
  const ready = f.here && (t.here === t.total || t.stage === 'done');
  if (onPC && ready && !isPhoto(name) && !isVideo(name) && !isSound(name)) return pcDo('open', f);
  const plain = () => el('div', { className: 'plain' }, f.thumb ? el('img', { src: `/t/${f.id}`, alt: name }) : el('span', { className: 'leaf' }, ending(name) || 'file'));
  const hint = iOS && !canShare && isPhoto(name) ? 'Press and hold the picture to save it to Photos.' : '';
  const about = el('span', {}, hint || [t.files.length > 1 && `${n + 1} of ${t.files.length}`, size(f.size)].filter(Boolean).join(' · '));
  let face = plain();
  if (ready && isPhoto(name)) {
    face = el('img', { src, alt: name });
    face.onerror = () => face.replaceWith(plain());
  } else if (ready && (isVideo(name) || isSound(name))) {
    face = el(isVideo(name) ? 'video' : 'audio', { src: `${src}?view`, controls: true, playsInline: true, autoplay: true });
    if (isVideo(name)) {
      // iPhones film in HEVC. Without a decoder for it, Windows plays only the sound, or nothing at all.
      const blind = () => fill(about, onPC ? [`${MAC ? 'Your Mac' : 'Windows'} can’t show this kind of video on its own. The free `, el('a', { href: 'https://www.videolan.org/vlc/', target: '_blank', rel: 'noopener noreferrer' }, 'VLC player'), ' can.'] : 'This phone can’t play this kind of video.');
      if (f.thumb) face.poster = `/t/${f.id}`;
      face.onloadedmetadata = () => { if (!face.videoWidth) blind(); };
      face.onerror = () => { face.replaceWith(plain()); blind(); };
    }
  }
  const go = by => look(id, (n + by + t.files.length) % t.files.length);
  fill(box,
    face,
    el('div', { className: 'tools' },
      el('p', { tabIndex: -1, autofocus: true }, el('b', {}, name), about),
      t.files.length > 1 && round('back', 'Previous', () => go(-1)),
      t.files.length > 1 && round('next', 'Next', () => go(1)),
      ready && (onPC ? t.to === PC && button('Show in folder', () => pcDo('show', f)) : button('Save', () => save({ ...t, id: f.id, files: [f], count: 1, total: f.size }))),
      round('close', 'Close', () => box.close())),
  );
  box.onkeydown = e => { if (t.files.length > 1) ({ ArrowLeft: () => go(-1), ArrowRight: () => go(1) })[e.key]?.(); };
  box.onclick = e => { if (e.target === box) box.close(); };
  let x0;
  box.ontouchstart = e => { x0 = e.touches.length === 1 ? e.touches[0].clientX : null; };
  box.ontouchend = e => {
    const by = x0 === null ? 0 : e.changedTouches[0].clientX - x0;
    if (t.files.length > 1 && Math.abs(by) > 60) go(by < 0 ? 1 : -1);
  };
  if (!box.open) box.showModal();
}
$('#look').onclose = () => $('#look').replaceChildren();

// ---- Settings ----

/** Redraws the open sheet when something changes. */
let sheet = null;
const refreshSheet = () => { if (sheet && $('#sheet').open && !$('#sheet').contains(document.activeElement?.matches('input') ? document.activeElement : null)) sheet(); };

function openSheet(heading, body) {
  sheet = () => fill($('#sheet'), el('div', { className: 'top' }, el('h2', { id: 'sheet-title', tabIndex: -1, autofocus: true }, heading), round('close', 'Close', () => $('#sheet').close())), body());
  sheet();
  if (!$('#sheet').open) $('#sheet').showModal();
}
$('#sheet').onclose = () => { sheet = null; };
$('#sheet').onclick = e => { if (e.target === $('#sheet')) $('#sheet').close(); };

const field = (label, value, onsave) => {
  const input = el('input', { value, spellcheck: false, onchange: () => onsave(input.value.trim()) });
  input.onkeydown = e => { if (e.key === 'Enter') input.blur(); };
  return el('label', { className: 'field' }, el('span', {}, label), input);
};
const toggle = (label, on, onset) => el('label', { className: 'switch' }, el('span', {}, label), el('input', { type: 'checkbox', checked: on, role: 'switch', onchange: e => onset(e.target.checked) }));

function addPhone() {
  openSheet('Add a phone', () => {
    if (!view.join?.url) return [el('p', {}, 'This PC isn’t on a network right now.'), linkPart()];
    return [
      view.link && el('p', {}, 'First join this PC’s Wi-Fi:'),
      view.link && el('div', { className: 'pair' }, code(view.link.qr, 'Code that joins the Wi-Fi'), el('p', {}, el('b', {}, view.link.name), el('br'), 'Password ', el('b', {}, view.link.pass))),
      el('p', {}, view.link ? 'Then scan this:' : 'Point its camera here. It needs to be on the same Wi-Fi as this PC.'),
      code(view.join.qr, 'Square code for your phone’s camera'),
      byHand(view.join, view.networks),
    ];
  });
}

// macOS doesn't let programs start a Wi-Fi.
const linkPart = () => !MAC && [
  toggle('Make a Wi-Fi for my phone', !!view.link, on => directLink(on)),
  el('p', { className: 'soft' }, view.link
    ? `“${view.link.name}” is on. Choose “Add a phone” to connect to it.`
    : 'For trains, hotels and slow routers. The phone connects straight to this PC and keeps its internet if the PC has any.'),
];

$('#gear').append(icon('gear'));
$('#gear').onclick = async () => {
  if (!view) return;
  if (!onPC) return openSheet('Settings', guestSettings);
  const win = await api('pc/windows', {}).catch(() => ({}));
  const set = async change => Object.assign(win, await api('pc/windows', change));
  openSheet('Settings', () => [
    field('Name of this PC', device(PC).name, name => api('me', { name })),
    el('div', { className: 'field' }, el('span', {}, 'Folder for received files'), el('p', { className: 'path' }, view.dir),
      button('Change', () => api('pc/choose', {}).catch(() => toast('That folder can’t be used.'))), button('Open', () => api('pc/folder', {}), 'text')),
    toggle('Sounds', !memory.get('quiet'), on => memory.set('quiet', on ? null : '1')),
    toggle(MAC ? 'Open at login' : 'Start with Windows', win.startup, startup => set({ startup })),
    MAC ? el('p', { className: 'soft' }, 'In Finder, drop files on Brimful in the Dock, or right-click them and choose Services › Send with Brimful.')
      : toggle('Show in Explorer under “Send to”', win.sendTo, sendTo => set({ sendTo })),
    view.reachable && linkPart(),
    others().length > 0 && el('h3', {}, 'Devices'),
    others().map(d => el('div', { className: 'line' }, el('span', {}, d.name, !d.on && el('small', {}, ' asleep')), button('Remove', () => api('pc/forget', { id: d.id }), 'text'))),
    el('div', { className: 'line end' }, version(), button('Quit Brimful', () => api('pc/quit', {}).then(() => { $('#sheet').close(); lost(true); }), 'text')),
  ]);
};

const version = () => el('small', {}, `Brimful ${view.version} · `, el('a', { href: 'licenses.txt', target: '_blank' }, 'Licences'));

function guestSettings() {
  const me = device(view.me);
  // Always the plain address: the Shortcuts app refuses certificates it doesn't know.
  const drop = `http://${location.hostname}:${view.port}/drop?key=${key}`;
  return [
    field('Name of this device', me.name, name => api('me', { name })),
    toggle('Sounds', !memory.get('quiet'), on => memory.set('quiet', on ? null : '1')),
    phone && !isSecureContext && view.private && [
      el('h3', {}, iOS ? 'Save straight to Photos' : 'Use a private connection'),
      el('p', {}, iOS
        ? 'Safari allows that on private connections only. Your PC made its own certificate for this, which Safari doesn’t know, so it warns you once: choose “Show Details”, then “visit this website”.'
        : 'Encrypts everything on its way. Your PC made its own certificate for this, which the browser doesn’t know, so it warns you once: choose “Advanced”, then “Proceed”.'),
      button('Switch to the private page', goPrivate),
    ],
    iOS && [
      el('h3', {}, 'Send from any app'),
      el('p', {}, 'Puts Brimful in the Share menu of Photos, Files and the rest. Takes two minutes, once:'),
      el('ol', {},
        el('li', {}, 'Open the Shortcuts app, tap +, and call it Brimful.'),
        el('li', {}, 'Tap ⓘ and switch on “Show in Share Sheet”.'),
        el('li', {}, 'Add “Repeat with Each”. It should use “Shortcut Input”.'),
        el('li', {}, 'Inside it, add “Get Contents of URL” and paste the address below.'),
        el('li', {}, 'Open its details: Method “POST”, Request Body “Form”. Add a File field called “file” and choose “Repeat Item”.')),
      button('Copy the address', () => copy(drop)),
      el('p', { className: 'soft' }, 'Keep that address to yourself. It lets anyone on your network send files as this phone.'),
    ],
    el('div', { className: 'line end' }, version(), button('Remove this device', () => { memory.set('was', null); api('me', { leave: true }).then(() => $('#sheet').close()); }, 'text')),
  ];
}

// ---- Go ----

$('#write button').append(icon('up'));
$('#files').append(icon('plus'), el('span', { className: 'long' }, phone ? 'Send photos or files' : 'Choose files'), el('span', { className: 'short' }, 'Files'));
$('#files').ariaLabel = $('#files .long').textContent;
fill($('#hint'), ...onPC
  ? [el('h3', {}, 'Drop files on a glass.'), el('p', {}, 'They pour straight into that phone. Whatever it sends you lands here.')]
  : [el('h3', {}, 'You’re connected.'), el('p', {}, 'What you send lands on your PC. What it sends you shows up here.')]);
$('#clear').onclick = () => api('pc/clear', {});
setInterval(() => { if (view && !document.hidden) drawFeed(); }, 30000);
// When bytes stop coming, so do the updates. Don't leave the last speed standing there, or pour on.
setInterval(() => { if (document.body.classList.contains('moving') && !document.hidden) pour(); }, 1000);
start();
