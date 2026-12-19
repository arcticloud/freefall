/* Heffy concept page, grokbot v2. Plain JS, no dependencies. */
(() => {
'use strict';
const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const RM = matchMedia('(prefers-reduced-motion: reduce)').matches;
const EASE = 'cubic-bezier(.2,.9,.25,1)';
const rnd = (a, b) => a + Math.random() * (b - a);

/* ---------------------------------------------------------------
   1. Companions. `art` is null until the final drawings land; then set
   art: 'svg' (or 'png') and drop files at assets/ch/<id>/<state>.<ext>.
---------------------------------------------------------------- */
const COMPANIONS = [   /* one accent for the whole family (the --kami CSS variable); the re-skin swaps the character */
  { id: 'plane',    name: 'Paper plane', s: 140 },
  { id: 'crane',    name: 'Paper crane', s: 136 },
  { id: 'arrow',    name: 'Folded arrow', s: 128 },
  { id: 'cat',      name: 'Cat paw', s: 136 },
  { id: 'dog',      name: 'Dog paw', s: 136 },
  { id: 'gecko',    name: 'Gecko hand', s: 136 },
  { id: 'hedgehog', name: 'Hedgehog', s: 168 },
  { id: 'pincer',   name: 'Robot pincer', s: 136 },
  { id: 'glove',    name: 'Robot glove', s: 136 },
  { id: 'finger',   name: 'Robot finger', s: 128 },
];
const byId = Object.fromEntries(COMPANIONS.map(c => [c.id, c]));
const STATES = ['idle', 'wake', 'listening', 'thinking', 'working', 'waiting', 'done', 'error', 'stopped'];
let current = 'plane';
try { const s = localStorage.getItem('heffy-companion'); if (s && byId[s]) current = s; } catch (e) {}

function chId(el) { return el.dataset.ch === 'current' || !el.dataset.ch ? current : el.dataset.ch; }

/* ---------------------------------------------------------------
   Character images. One slot for every character on the page:
   assets/ch/<id>/<state>.<ext> (and <state>-s for small sizes), listed in
   assets/ch/manifest.js by _tools/sync_mascot.py. Swap the drawings there,
   re-run the sync, and the whole page follows.
---------------------------------------------------------------- */
const CH = Object.fromEntries((window.HEFFY_CH || []).map(c => [c.id, c]));
if (CH.plane && !CH[current]) current = 'plane';
function chSrc(id, st, small) {
  const c = CH[id] || CH.plane; if (!c) return null;
  return `assets/ch/${c.id}/${st}${small ? '-s.' + c.sext : '.' + c.ext}`;
}
const warmed = new Set();
function warm(id, sts = STATES) {
  if (!CH[id]) return;
  sts.forEach(st => { const k = id + st; if (warmed.has(k)) return; warmed.add(k); const i = new Image(); i.decoding = 'async'; i.src = chSrc(id, st); });
}
function paint(el) {
  const c = byId[chId(el)] || byId.plane, st = el.dataset.state || 'idle';
  if (!el._built) {
    el.innerHTML = '<span class="lean"><span class="hover"><span class="body"></span><span class="trail"><i></i><i></i><i></i></span></span></span><span class="prop"></span>';
    el._built = true;
  }
  const body = el.querySelector('.body');
  const w = el.getBoundingClientRect().width || parseFloat(getComputedStyle(el).width) || 64;
  const src = chSrc(c.id, st, w <= 48);
  el.classList.toggle('art', !!src);
  if (src) {
    let img = body.querySelector('img');
    if (!img) { body.innerHTML = '<img alt="" draggable="false" decoding="async">'; img = body.firstChild; }
    if (img.getAttribute('src') !== src) {
      el._want = src;
      if (!img.getAttribute('src')) img.setAttribute('src', src);
      else { const n = new Image(); n.src = src; (n.decode ? n.decode() : Promise.resolve()).catch(() => {}).then(() => { if (el._want === src) img.setAttribute('src', src); }); }
    }
  } else body.innerHTML = '';
  if (st === 'done' && !RM && !el.dataset.static && w > 40) confetti(el);
}
/* where the tip is inside the square box, as a share of the box size (image is contained, centred) */
function tipOf(el) {
  const c = CH[chId(el)] || CH.plane;
  if (!el.classList.contains('art') || !c) return [.13, .12];
  const [cw, chh] = c.canvas, s = Math.max(cw, chh);
  return [(c.tip[0] + (s - cw) / 2) / s, (c.tip[1] + (s - chh) / 2) / s];
}
function aimFly(el, x, y, dur) { const s = el.offsetWidth, t = tipOf(el); return flyTo(el, x - s * t[0], y - s * t[1], dur); }
function setState(el, st) {
  if (!el || el.dataset.state === st) return;
  el.dataset.state = st;
  const b = el.querySelector('.body');
  if (b) { b.style.animation = 'none'; void b.offsetWidth; b.style.animation = ''; }
  paint(el);
}
function confetti(el) {
  const box = document.createElement('span');
  box.className = 'confetti';
  const cols = ['#FFCE3A', '#22C993', 'var(--kami-l)', '#F5F6F9'];
  for (let i = 0; i < 12; i++) {
    const t = document.createElement('i'), a = (i / 12) * Math.PI * 2 + rnd(-.2, .2), d = rnd(.5, .9) * el.offsetWidth;
    t.style.setProperty('--x', Math.cos(a) * d + 'px');
    t.style.setProperty('--y', Math.sin(a) * d * .8 + 'px');
    t.style.setProperty('--r', rnd(-260, 260) + 'deg');
    t.style.setProperty('--c', cols[i % 4]);
    box.appendChild(t);
  }
  el.appendChild(box);
  setTimeout(() => box.remove(), 1000);
}

const allCh = () => $$('.ch');
allCh().forEach(paint);

/* visibility: hover + blinks only for characters on screen */
const visible = new Set();
const io = new IntersectionObserver(es => es.forEach(e => {
  const el = e.target;
  if (e.isIntersecting) { visible.add(el); if (!RM && !el.dataset.static) el.classList.add('live'); }
  else { visible.delete(el); el.classList.remove('live'); }
}), { rootMargin: '40px' });
allCh().forEach(el => { io.observe(el); el.querySelector('.hover').style.animationDelay = rnd(-2.4, 0).toFixed(2) + 's'; });

if (!RM) setInterval(() => {
  const now = performance.now();
  visible.forEach(el => {
    if (el.dataset.static) return;
    if (!el._nb) el._nb = now + rnd(800, 5000);
    if (now > el._nb) {
      el._nb = now + rnd(3000, 6000);
      const body = el.querySelector('.body');
      if (el.classList.contains('art')) return;
      const svg = body.querySelector('svg');
      if (svg) { svg.classList.add('blink'); setTimeout(() => svg.classList.remove('blink'), 150); }
    }
  });
}, 200);

/* pointer follow: pupils shift and the body leans a little */
let ptr = null;
addEventListener('pointermove', e => { ptr = [e.clientX, e.clientY]; if (!raf) raf = requestAnimationFrame(follow); }, { passive: true });
let raf = 0;
function follow() {
  raf = 0;
  if (!ptr) return;
  visible.forEach(el => {
    if (!el.dataset.follow && !el.closest('.crew')) return;
    const r = el.getBoundingClientRect(), cx = r.left + r.width * .4, cy = r.top + r.height * .55;
    const dx = ptr[0] - cx, dy = ptr[1] - cy, d = Math.hypot(dx, dy) || 1, k = Math.min(1, d / 400);
    el.style.setProperty('--fx', (dx / d * 3.2 * k).toFixed(2) + 'px');
    el.style.setProperty('--fy', (dy / d * 3.2 * k).toFixed(2) + 'px');
    if (!RM) el.querySelector('.lean').style.transform = `rotate(${Math.max(-7, Math.min(7, dx / 70)).toFixed(2)}deg)`;
  });
}

/* arc flight for absolutely positioned characters inside a scene */
function flyTo(el, x, y, dur = 900) {
  const from = el._pos || [x, y];
  el._pos = [x, y];
  if (RM || !el.animate) { el.style.transform = `translate(${x}px,${y}px)`; return Promise.resolve(); }
  const mx = (from[0] + x) / 2, my = Math.min(from[1], y) - Math.max(24, Math.abs(x - from[0]) * .18);
  const bank = x < from[0] ? -10 : 8;
  const a = el.animate([
    { transform: `translate(${from[0]}px,${from[1]}px) rotate(0deg)` },
    { transform: `translate(${from[0] + (from[0] - x) * .04}px,${from[1] + 4}px) rotate(${-bank / 2}deg)`, offset: .1 },
    { transform: `translate(${mx}px,${my}px) rotate(${bank}deg)`, offset: .5 },
    { transform: `translate(${x}px,${y}px) rotate(${-bank * .35}deg)`, offset: .86 },
    { transform: `translate(${x}px,${y}px) rotate(0deg)` },
  ], { duration: dur, easing: EASE, fill: 'forwards' });
  return a.finished.then(() => { el.style.transform = `translate(${x}px,${y}px)`; a.cancel(); }).catch(() => {});
}
function placeAt(el, x, y) { el._pos = [x, y]; el.style.transform = `translate(${x}px,${y}px)`; }
/* point of a target inside a scene (character nose = top-left) */
function rel(target, scene, ax = .5, ay = .5) {
  const a = target.getBoundingClientRect(), b = scene.getBoundingClientRect();
  return [a.left - b.left + a.width * ax, a.top - b.top + a.height * ay];
}

/* clock that only runs while its section is on screen and not paused */
function makeClock(root) {
  const c = { on: false, paused: false, gen: 0 };
  new IntersectionObserver(es => { c.on = es[0].isIntersecting; }, { threshold: .15 }).observe(root);
  c.wait = (ms, g) => new Promise((res, rej) => {
    let left = ms, last = performance.now();
    const tick = now => {
      if (g !== undefined && g !== c.gen) return rej('cancel');
      if (c.on && !c.paused) left -= now - last;
      last = now;
      left <= 0 ? res() : requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
  return c;
}
const loopForever = async (clock, fn) => { for (;;) { const g = clock.gen; try { await fn(g); } catch (e) { if (e !== 'cancel') { console.error(e); return; } } } };

/* ---------------------------------------------------------------
   2. Demo loops
---------------------------------------------------------------- */
/* Rendered loops from the demo agent. tl = transcript cues in seconds of the video:
   [t, 'wake'] [t, 'say', dur] [t, 'think'] [t, 'work', text] [t, 'step', text]
   [t, 'ask'] [t, 'yes'] [t, 'done', text] */
const LOOPS = [
  { id: 'invoices', chip: 'Email the invoices to Anna', file: 'assets/loops/02-invoices-to-anna',
    said: 'Heffy, find last month’s invoices and email them to Anna.',
    ask: { q: 'Send the email to Anna?', yes: 'Yes', no: 'No' },
    tl: [[.3, 'wake'], [.5, 'say', 2.3], [3.1, 'think'], [3.5, 'work', 'Finding the invoices'], [4.3, 'step', 'Found last month’s invoices'],
      [4.3, 'work', 'Selecting 3 files'], [5.4, 'step', 'Selected 3 PDFs'], [5.5, 'work', 'Writing to Anna'], [9.0, 'step', 'Wrote the email'],
      [9.2, 'ask'], [10.2, 'yes'], [10.3, 'work', 'Sending'], [10.55, 'done', 'Sent to Anna.']] },
  { id: 'wake', chip: 'Call it by name', file: 'assets/loops/04-wake-word',
    said: 'Heffy, scroll down.',
    tl: [[.4, 'wake'], [.5, 'say', .9], [1.7, 'think'], [2.0, 'work', 'Scrolling down'], [2.9, 'done', 'Scrolled down.'],
      [3.2, 'new'], [3.6, 'wake'], [3.7, 'say', 1.1, '\u0425\u0435\u0444\u0444\u0438, \u043e\u0442\u043a\u0440\u043e\u0439 \u0431\u0440\u0430\u0443\u0437\u0435\u0440.'], [5.2, 'work', 'Opening the browser'], [6.6, 'done', 'The browser is open.'],
      [6.9, 'new'], [8.4, 'step', 'You renamed it to Juno in Settings'],
      [8.9, 'wake'], [9.0, 'say', 1.0, 'Juno, close this window.'], [10.2, 'work', 'Closing the window'], [11.0, 'done', 'Closed.']] },
  { id: 'background', chip: 'Make a chart while I type', file: 'assets/loops/11-background',
    said: 'Heffy, make a chart of the sales by month.',
    tl: [[.4, 'wake'], [.5, 'say', 1.9], [2.7, 'think'], [3.2, 'work', 'Selecting the sales in Excel'], [4.4, 'step', 'Selected Month and Sales'],
      [4.5, 'work', 'Adding a chart'], [5.8, 'step', 'Added a column chart'], [6.2, 'done', 'Chart added. You kept typing in Word.']] },
  { id: 'safety', chip: 'Pay my electricity bill', file: 'assets/loops/07-safety',
    said: 'Heffy, pay my electricity bill.',
    ask: { q: 'Pay $84.20 to City Power?', yes: 'Yes', no: 'No' },
    tl: [[.4, 'wake'], [.5, 'say', 1.5], [2.2, 'think'], [2.5, 'work', 'Looking at the sign-in page'], [3.7, 'step', 'Your password is hidden from Heffy'],
      [4.4, 'work', 'Signing in'], [5.3, 'step', 'Signed in'], [5.4, 'work', 'Opening the bill'], [6.0, 'step', 'Found the December bill'],
      [6.5, 'ask'], [7.9, 'yes'], [8.05, 'work', 'Paying'], [8.45, 'done', 'Paid. The bill is settled.']] },
  { id: 'browser', hero: false, chip: 'Open the browser', file: 'assets/loops/01-open-browser', said: 'Heffy, open the browser.', tl: [] },
  { id: 'dark', hero: false, chip: 'Turn on dark mode', file: 'assets/loops/03-dark-mode', done: 4.5, end: 6.4, said: 'Heffy, turn on dark mode.', tl: [] },
  { id: 'photos', hero: false, chip: 'Rename the photos by date', file: 'assets/loops/12-rename-photos', done: 6.9, end: 8.4, said: 'Heffy, rename these photos by date.', tl: [] },
  { id: 'form', hero: false, chip: 'Fill the form from my CV', file: 'assets/loops/13-fill-form', done: 7.7, end: 9.1, said: 'Heffy, fill this form from my CV.', tl: [] },
];
/* more recordings for the use-case layouts (no transcript, they just loop) */
LOOPS.push(
  { id: 'excel', hero: false, chip: 'Open Excel', file: 'assets/loops/05-open-excel', said: 'Heffy, open Excel.', tl: [] },
  { id: 'draw', hero: false, chip: 'Show me where', file: 'assets/loops/06-draw-on-screen', said: 'Heffy, show me where to turn on Bluetooth.', tl: [] },
  { id: 'monitors', hero: false, chip: 'Open Mail on screen 2', file: 'assets/loops/09-multi-monitor', said: 'Heffy, open Mail.', tl: [] },
  { id: 'stop', hero: false, chip: 'Stop', file: 'assets/loops/10-stop', said: 'Heffy, stop.', tl: [] },
);
const loopById = Object.fromEntries(LOOPS.map(l => [l.id, l]));
const HERO = LOOPS.filter(l => l.hero !== false);
const PHONE = matchMedia('(max-width:760px)');

function videoEl(file, label, phone) {
  const v = phone && PHONE.matches ? '-phone' : '-desk';
  const el = document.createElement('video');
  el.muted = true; el.playsInline = true; el.preload = 'none';
  el.setAttribute('muted', ''); el.setAttribute('playsinline', '');
  el.poster = `${file}${v}-poster.webp`;
  el.style.background = `#0B0C0F url(${file}${v}-poster.webp) center/cover no-repeat`;
  el.setAttribute('aria-label', label);
  el.innerHTML = `<source src="${file}${v}.webm" type="video/webm"><source src="${file}${v}.mp4" type="video/mp4">`;
  return el;
}

$$('[data-loop-slot]:not(#screen)').forEach(host => {
  const id = host.dataset.loop;
  if (loopById[id]) {
    const L = loopById[id], v = videoEl(L.file, `${L.chip}: a recording of Heffy doing it`, host.dataset.phone === '1');
    v.loop = true; host.appendChild(v);
    new IntersectionObserver(es => { es[0].isIntersecting && !RM ? v.play().catch(() => {}) : v.pause(); }, { threshold: .25 }).observe(host);
  }
});

/* ---------------------------------------------------------------
   3. Hero player: the rendered loop plays, the transcript follows it.
---------------------------------------------------------------- */
(() => {
  const player = $('#player'), saidEl = $('#said'), acts = $('#acts'), chipsEl = $('#chips'), ticks = $('#ticks');
  const stateChip = $('#stateChip'), heroCh = $('[data-bind=hero]'), perch = $('#perch'), screen = $('#screen');
  const wave = $$('.you .wave i'), pp = $('#pp');
  if (!player || !saidEl || !acts || !chipsEl || !ticks || !stateChip || !heroCh || !screen || !pp) return;
  const LABEL = { idle: 'Ready', wake: 'Heard its name', listening: 'Listening', thinking: 'Thinking', working: 'Working', waiting: 'Waiting for you', done: 'Done' };
  let idx = 0, vid = null, fired = 0, onScreen = false, userPaused = false, waveT = 0, raf = 0;

  HERO.forEach((l, i) => {
    const b = document.createElement('button');
    b.type = 'button'; b.className = 'chip'; b.setAttribute('role', 'tab'); b.id = 'chip-' + l.id;
    /* a job card: a still from its recording, the job, what you'd say, and a progress line while it plays */
    b.innerHTML = `<span class="tj-th" style="background-image:url(${l.file}-desk-poster.webp)" aria-hidden="true"><span class="tj-ic"><svg class="tj-play" viewBox="0 0 12 12"><path d="M3.5 2.2v7.6L10 6z"/></svg><span class="tj-eq"><i></i><i></i><i></i></span></span></span>`
      + `<span class="tj-tx"><b>${l.chip}</b><span>“${l.said}”</span></span><span class="tj-pr" aria-hidden="true"><i></i></span>`;
    b.setAttribute('aria-controls', 'player');
    b.addEventListener('click', () => { load(i); if (perch) { setState(perch, 'wake'); setTimeout(() => setState(perch, 'idle'), 700); } });
    chipsEl.appendChild(b);
    const t = document.createElement('i'); t.innerHTML = '<b></b>'; ticks.appendChild(t);
  });
  chipsEl.addEventListener('keydown', e => {
    if (!['ArrowRight', 'ArrowLeft'].includes(e.key)) return;
    const bs = $$('.chip', chipsEl), n = (idx + (e.key === 'ArrowRight' ? 1 : -1) + bs.length) % bs.length;
    bs[n].focus(); bs[n].click();
  });

  function state(s) { stateChip.dataset.s = s; stateChip.lastElementChild.textContent = LABEL[s] || s; setState(heroCh, s); if (perch) setState(perch, s === 'working' ? 'thinking' : s); }
  function setWave(on) {
    clearInterval(waveT);
    if (!on || RM) { wave.forEach(i => i.style.height = '6px'); return; }
    waveT = setInterval(() => wave.forEach(i => i.style.height = rnd(4, 22).toFixed(0) + 'px'), 110);
  }
  function live(st, html, cls = '') {
    let li = acts.querySelector('li.live');
    if (!li) {
      li = document.createElement('li'); li.className = 'live';
      li.innerHTML = '<span class="ch" data-ch="current"></span><span class="t"></span>';
      acts.appendChild(li); li.firstChild.dataset.state = st; paint(li.firstChild);
    }
    li.className = 'live ' + cls; setState(li.firstChild, st);
    li.querySelector('.t').innerHTML = html; acts.appendChild(li);
  }
  function step(text) { const li = document.createElement('li'); li.className = 'step'; li.textContent = text; acts.insertBefore(li, acts.querySelector('li.live')); }
  function clearAsk() { const c = player.querySelector('.ask-inline'); if (c) c.remove(); }

  function reset() {
    acts.innerHTML = ''; clearAsk(); saidEl.textContent = ''; setWave(false); state('idle'); fired = 0;
  }
  function fire(L, ev) {
    const [t, kind, arg] = ev;
    if (kind === 'wake') state('wake');
    if (kind === 'say') { L._cur = ev[3] || L.said; saidEl.textContent = ''; state('listening'); setWave(true); }
    if (kind === 'new') { acts.innerHTML = ''; clearAsk(); saidEl.textContent = ''; setWave(false); state('idle'); }
    if (kind === 'think') { saidEl.textContent = L._cur || L.said; setWave(false); state('thinking'); live('thinking', '<span>Thinking</span>', 'shim'); }
    if (kind === 'work') { state('working'); live('working', `<span>${arg}</span>`, 'shim'); }
    if (kind === 'step') step(arg);
    if (kind === 'ask') {
      state('waiting'); live('waiting', '<b>Waiting for you</b>');
      const card = document.createElement('div'); card.className = 'ask-inline';
      card.innerHTML = `<span class="ask-k"><i></i>Needs your OK</span><strong>${L.ask.q}</strong><div class="choices"><span class="c-yes">${L.ask.yes}</span><span>${L.ask.no}</span></div>`;
      acts.after(card);
    }
    if (kind === 'yes') { const y = player.querySelector('.ask-inline .c-yes'); if (y) y.classList.add('press'); setTimeout(clearAsk, 260); step('Approved in this demo'); }
    if (kind === 'done') { state('done'); live('done', `<b>Done</b>&nbsp; ${arg}`, 'ok'); }
  }
  function tick() {
    raf = 0;
    if (!vid) return;
    const L = HERO[idx], ct = vid.currentTime, dur = vid.duration || 10;
    if (ct + .05 < (vid._last || 0)) reset();           // looped back
    vid._last = ct;
    while (fired < L.tl.length && L.tl[fired][0] <= ct) fire(L, L.tl[fired++]);
    const say = L.tl.filter(e => e[1] === 'say' && e[0] <= ct).pop();
    if (say && ct < say[0] + say[2] + .3) {
      const line = say[3] || L.said, n = Math.min(line.length, Math.round((ct - say[0]) / say[2] * line.length));
      saidEl.innerHTML = line.slice(0, n) + '<i class="cur"></i>';
    }
    ticks.children[idx].firstChild.style.transform = `scaleX(${Math.min(1, ct / dur)})`;
    { const pr = chipsEl.children[idx] && chipsEl.children[idx].querySelector('.tj-pr i'); if (pr) pr.style.transform = `scaleX(${Math.min(1, ct / dur)})`; }
    if (!vid.paused) raf = requestAnimationFrame(tick);
  }
  function load(i) {
    idx = i;
    const L = HERO[i];
    $$('.chip', chipsEl).forEach((c, j) => { c.setAttribute('aria-selected', j === i ? 'true' : 'false'); c.tabIndex = j === i ? 0 : -1; });
    $$('i b', ticks).forEach((b, j) => b.style.transform = `scaleX(${j < i ? 1 : 0})`);
    $$('.tj-pr i', chipsEl).forEach(b => b.style.transform = 'scaleX(0)');
    if (vid) vid.remove();
    vid = videoEl(L.file, `Recording: ${L.said.replace(/^Heffy, /, 'Heffy is asked to ')}`, true);
    vid.addEventListener('play', () => { if (!raf) raf = requestAnimationFrame(tick); player.classList.remove('paused'); chipsEl.classList.remove('paused-all'); pp.setAttribute('aria-label', 'Pause demo'); });
    vid.addEventListener('pause', () => { player.classList.add('paused'); chipsEl.classList.add('paused-all'); pp.setAttribute('aria-label', 'Play demo'); tick(); });
    vid.addEventListener('ended', () => { tick(); setTimeout(() => load((idx + 1) % HERO.length), 900); });
    screen.appendChild(vid);
    reset(); vid._last = 0;
    if (RM) { player.classList.add('paused'); vid.preload = 'metadata'; L.tl.forEach(e => fire(L, e)); clearAsk(); saidEl.textContent = L.said; return; }
    if (onScreen && !userPaused) vid.play().catch(() => player.classList.add('paused'));
  }
  pp.addEventListener('click', () => {
    if (!vid) return;
    if (vid.paused) { userPaused = false; if (RM) { reset(); } vid.play().catch(() => {}); } else { userPaused = true; vid.pause(); }
  });
  new IntersectionObserver(es => {
    onScreen = es[0].isIntersecting;
    if (!vid) return;
    if (onScreen && !userPaused && !RM) vid.play().catch(() => {}); else if (!onScreen) vid.pause();
  }, { threshold: .2 }).observe(player);
  PHONE.addEventListener('change', () => load(idx));
  load(0);
})();


/* ---------------------------------------------------------------
   5. Small scenes
---------------------------------------------------------------- */
/* wake word: English, Russian, renamed */
(() => {
  const root = $('#wakeScene'); if (!root) return;
  const ch = $('[data-bind=wake]', root), wv = $('.wake-wave', root), nm = $('.w-name', root), rest = $('.w-rest', root);
  const field = $('#wakeName'), lang = $('#wakeLang');
  for (let i = 0; i < 34; i++) wv.appendChild(document.createElement('i'));
  const bars = [...wv.children];
  const P = [
    { set: 'Heffy', name: 'Heffy,', rest: 'open my calendar.', lang: 'EN' },
    { set: 'Heffy', name: 'Хеффи,', rest: 'открой почту.', lang: 'RU' },
    { set: 'Pip', name: 'Pip,', rest: 'open my calendar.', lang: 'EN' },
  ];
  const clock = makeClock(root);
  let n = 0;
  loopForever(clock, async g => {
    const w = ms => clock.wait(ms, g), p = P[n];
    if (field.textContent !== p.set) { field.classList.add('swap'); field.textContent = p.set; await w(900); field.classList.remove('swap'); }
    lang.textContent = p.lang;
    nm.textContent = '“' + p.name; rest.textContent = p.rest + '”';
    nm.classList.remove('on'); rest.classList.remove('on');
    bars.forEach(b => { b.style.height = '12%'; b.classList.remove('hot'); });
    setState(ch, 'idle'); await w(900);
    for (let i = 0; i < 9; i++) { bars[i].style.height = rnd(45, 100) + '%'; bars[i].classList.add('hot'); await w(45); }
    nm.classList.add('on'); setState(ch, 'wake'); await w(650);
    setState(ch, 'listening'); rest.classList.add('on');
    for (let i = 9; i < bars.length; i++) { bars[i].style.height = rnd(20, 80) + '%'; await w(40); }
    await w(1500);
    setState(ch, 'thinking'); await w(1200);
    n = (n + 1) % P.length;
  });
})();

/* opens apps by name */
(() => {
  const root = $('#openScene'); if (!root) return;
  const q = $('#openQ'), win = $('#openWin'), name = $('#openName'), ch = $('.sc-ch', root), bar = $('.os-win-bar', root);
  const apps = $$('.os-app', root), list = [['Excel', '#1F9D55'], ['Calendar', 'var(--kami)'], ['Paint', '#FF4A6B']];
  const clock = makeClock(root); let n = 0;
  loopForever(clock, async g => {
    const w = ms => clock.wait(ms, g), [app, col] = list[n];
    win.classList.remove('on'); apps.forEach(a => a.classList.remove('hit', 'dim')); q.textContent = '';
    placeAt(ch, root.clientWidth - 62, 4); setState(ch, 'listening'); await w(700);
    for (const c of app) { q.textContent += c; await w(90); }
    setState(ch, 'working');
    apps.forEach(a => a.classList.toggle(a.dataset.app === app ? 'hit' : 'dim', true));
    const t = apps.find(a => a.dataset.app === app), [x, y] = rel(t, root, .7, .5);
    await aimFly(ch, x, y, 800); await w(300);
    name.textContent = app; bar.style.background = col; win.classList.add('on');
    await w(500); setState(ch, 'done'); await w(2200);
    n = (n + 1) % list.length;
  });
})();

/* draws on screen: outline the button, an arrow from the label, then the label */
(() => {
  const root = $('#drawScene'); if (!root) return;
  const ch = $('.sc-ch', root), tgt = $('.dr-target', root), ink = $('.dr-ink', root), label = $('.dr-label', root), clock = makeClock(root);
  function layout() {
    const W = root.clientWidth, H = root.clientHeight;
    ink.setAttribute('viewBox', `0 0 ${W} ${H}`);
    const [x0, y0] = rel(tgt, root, 0, 0), tw = tgt.offsetWidth, th = tgt.offsetHeight;
    const bx = x0 - 7, by = y0 - 7, bw = tw + 14, bh = th + 14;
    const box = $('.dr-box', ink); box.setAttribute('x', bx); box.setAttribute('y', by); box.setAttribute('width', bw); box.setAttribute('height', bh);
    const [lx, ly] = rel(label, root, 1, .5), ex = bx - 6, ey = by + bh / 2;
    $('.dr-arrow', ink).setAttribute('d', `M${lx + 8} ${ly} C ${lx + 40} ${ly - 30}, ${ex - 40} ${ey - 26}, ${ex} ${ey}`);
    $('.dr-head', ink).setAttribute('d', `M${ex - 12} ${ey - 9} L${ex} ${ey} L${ex - 13} ${ey + 5}`);
  }
  loopForever(clock, async g => {
    const w = ms => clock.wait(ms, g);
    root.classList.remove('go'); layout(); setState(ch, 'idle'); { const [, hy] = rel($('.dr-h', root), root, 0, 0); placeAt(ch, root.clientWidth - ch.offsetWidth - 30, hy - 6); } await w(900); /* starts at the empty end of the title row */
    setState(ch, 'working');
    const [x, y] = rel(tgt, root, 1, .2); /* the tip touches the right end of the button, the body stays off its label */
    await aimFly(ch, x + 3, y, 900);
    root.classList.add('go'); await w(2300);
    setState(ch, 'done'); await w(2400);
  });
})();

/* follows across monitors */
(() => {
  const root = $('#monScene'); if (!root) return;
  const ch = $('.sc-ch', root), p = $('#monPtr'), mons = $$('.mon-in', root), clock = makeClock(root);
  let side = 0;
  loopForever(clock, async g => {
    const w = ms => clock.wait(ms, g);
    const [x, y] = rel(mons[side], root, .62, .55);
    p.style.transform = `translate(${x}px,${y}px)`;
    $$('.mon-s', root).forEach((m, i) => m.classList.toggle('here', i === side));
    await w(700);
    setState(ch, 'working');
    await aimFly(ch, x - 16, y - 12, 1000);
    setState(ch, 'idle');
    await w(1600);
    side = 1 - side;
  });
})();

/* modes: tabs + background typing + dry-run plan */
(() => {
  const root = $('#modes'); if (!root) return;
  const tabs = $$('.seg [role=tab]', root), line = $('#modeLine');
  const LINES = { 'm-dry': 'It lists the steps and touches nothing.', 'm-bg': 'It works in one app while you keep using another.', 'm-drive': 'It takes the mouse, and you can watch every click.' };
  const pick = t => {
    tabs.forEach(b => { const on = b === t; b.setAttribute('aria-selected', on); b.tabIndex = on ? 0 : -1; $('#' + b.getAttribute('aria-controls')).hidden = !on; });
    line.textContent = LINES[t.id];
  };
  tabs.forEach(t => t.addEventListener('click', () => pick(t)));
  root.querySelector('.seg').addEventListener('keydown', e => {
    if (!['ArrowRight', 'ArrowLeft'].includes(e.key)) return;
    const i = tabs.findIndex(t => t.getAttribute('aria-selected') === 'true'), n = (i + (e.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length;
    tabs[n].focus(); pick(tabs[n]);
  });
  /* background */
  const bg = $('#bgScene'), typ = $('#bgType'), cells = $$('.fill', bg), bch = $('.bg-ch', bg), itw = $('.mw-it', bg);
  const TXT = 'Lunch with Sam at one, then finish the deck.';
  const c1 = makeClock(bg);
  loopForever(c1, async g => {
    const w = ms => c1.wait(ms, g);
    typ.textContent = ''; cells.forEach(c => { c.textContent = ''; c.classList.remove('cur'); });
    placeAt(bch, itw.clientWidth - 52, 6); setState(bch, 'working');
    let k = 0;
    const typer = (async () => { for (const ch of TXT) { typ.textContent += ch; await w(rnd(45, 110)); k++; } })();
    for (const c of cells) {
      const [x, y] = rel(c, itw, .74, .45); /* perch past the number, never on it */
      await aimFly(bch, x, y, 800);
      c.classList.add('cur'); await w(350); c.textContent = c.dataset.v; await w(500); c.classList.remove('cur');
    }
    setState(bch, 'done');
    await typer; await w(2200);
  });
  /* dry-run */
  const plan = $('#planScene'), items = $$('.plan-list li', plan), c2 = makeClock(plan);
  loopForever(c2, async g => {
    const w = ms => c2.wait(ms, g);
    items.forEach(i => i.classList.remove('on')); await w(600);
    for (const it of items) { it.classList.add('on'); await w(650); }
    await w(2400);
  });
})();

/* ---------------------------------------------------------------
   6. Companions row + re-skin
---------------------------------------------------------------- */
(() => {
  const crew = $('#crew'); if (!crew) return;
  const nameEl = $('#crewName'), undo = $('#crewUndo');
  let prev = null;
  /* every member the mascot agent has drawn (listed in art.js); their art loads as the row comes near */
  const CREW = Object.keys(CH).length ? COMPANIONS.filter(c => CH[c.id]) : COMPANIONS;
  if (!CREW.includes(byId[current])) current = 'plane';
  const big = CREW.length <= 6 ? 1.5 : 1;
  crew.classList.toggle('few', CREW.length <= 6);
  const build = () => CREW.forEach((c, i) => {
    const b = document.createElement('button');
    b.type = 'button'; b.className = 'mate'; b.style.setProperty('--i', i); b.style.setProperty('--s', Math.round(c.s * big) + 'px');
    { const DY = [0, -26, 10, -14, 20, -22, 6, -18, 14, -6], ROT = [-6, 5, -3, 8, -7, 3, -5, 9, -4, 6]; /* a loose flock, not a sticker grid */
      b.style.setProperty('--dy', DY[i % 10] + 'px'); b.style.setProperty('--rot', ROT[i % 10] + 'deg'); }
    b.setAttribute('aria-pressed', c.id === current ? 'true' : 'false');
    b.setAttribute('aria-label', c.name);
    b.innerHTML = `<span class="ch" data-ch="${c.id}" data-state="idle" aria-hidden="true"></span><span class="nm">${c.name}</span>`;
    b.addEventListener('click', () => { if (c.id !== current) { prev = current; choose(c.id); undo.hidden = false; } });
    crew.appendChild(b);
    const ch = b.firstChild; paint(ch); io.observe(ch);
    ch.querySelector('.hover').style.animationDelay = rnd(-2.4, 0).toFixed(2) + 's';
  });
  new IntersectionObserver((es, o) => {
    if (!es[0].isIntersecting) return; o.disconnect();
    CREW.forEach(c => warm(c.id, ['idle'])); build();
  }, { rootMargin: '900px 0px' }).observe(crew);
  undo.addEventListener('click', () => { if (prev) { choose(prev); prev = null; undo.hidden = true; } });
  new IntersectionObserver((es, o) => { if (es[0].isIntersecting) { crew.classList.add('in'); o.disconnect(); } }, { threshold: .25 }).observe(crew);
  /* now and then one of them reacts on its own */
  /* now and then two neighbours react together, a beat apart, then settle (a cast, not a screensaver) */
  if (!RM) {
    const react = () => {
      setTimeout(react, 4000 + Math.random() * 2000);
      if (!crew.classList.contains('in')) return;
      const m = $$('.mate .ch', crew); if (m.length < 2) return;
      const i = Math.floor(Math.random() * (m.length - 1)), st = ['done', 'listening', 'wake', 'waiting'][Math.floor(Math.random() * 4)];
      [m[i], m[i + 1]].forEach((el, k) => {
        if (!visible.has(el)) return;
        setTimeout(() => { setState(el, st); setTimeout(() => setState(el, 'idle'), 900); }, k * 180);
      });
    };
    setTimeout(react, 3000);
  }
  function choose(id) {
    current = id;
    try { localStorage.setItem('heffy-companion', id); } catch (e) {}
    $$('.mate', crew).forEach(b => b.setAttribute('aria-pressed', b.firstChild.dataset.ch === id ? 'true' : 'false'));
    nameEl.textContent = byId[id].name;
    warm(id);
    $$('.ch[data-ch=current]').forEach(el => {
      el.classList.remove('flip'); void el.offsetWidth; el.classList.add('flip');
      setTimeout(() => paint(el), RM ? 0 : 230);
    });
  }
  nameEl.textContent = byId[current].name;
})();
warm(current);

/* ---------------------------------------------------------------
   7. Native app scene
---------------------------------------------------------------- */
(() => {
  const root = $('#appScene'); if (!root) return;
  const inst = $('#installer'), prog = $('#inProg'), btn = $('#inBtn'), panel = $('#trayPanel'), tray = $('.tray-ch', root);
  const setWin = $('#setWin'), setBtn = $('.pn-gear', root), ruPill = $$('.sw-pills i', setWin)[1]; /* the Russian language pill */
  const ch = $('#appCh'), desk = $('.aw-desk', root);
  const aim = (el, ax, ay, d = 900) => { const [x, y] = rel(el, desk, ax, ay); return aimFly(ch, x, y, d); };
  /* beside Settings when there is room, otherwise on its title bar (phones show no window controls there) */
  const perchSet = d => { const [x, y] = rel(setWin, desk, 1, 0); const room = desk.clientWidth - x > ch.offsetWidth + 12;
    return aimFly(ch, room ? x + 10 : x - 40, room ? y + 44 : y + 6, d); };
  const clock = makeClock(root);
  loopForever(clock, async g => {
    const w = ms => clock.wait(ms, g);
    setWin.classList.remove('on'); ruPill.classList.remove('on'); inst.classList.remove('done'); prog.style.transition = 'none'; prog.style.width = '0'; btn.textContent = 'Install'; panel.classList.remove('on'); tray.classList.remove('hot');
    ch.style.opacity = '0'; setState(ch, 'idle');
    await w(1200);
    btn.classList.add('press'); await w(180); btn.classList.remove('press');
    btn.textContent = 'Installing';
    void prog.offsetWidth; prog.style.transition = ''; prog.style.width = '100%';
    /* the plane unfolds out of the installer while it fills */
    { const [x, y] = rel(inst, desk, 1, 0); placeAt(ch, Math.min(x - ch.offsetWidth * .55, desk.clientWidth - ch.offsetWidth - 8), y - ch.offsetHeight * .62 + (x > desk.clientWidth - 40 ? 30 : 0)); }
    ch.style.opacity = '1'; setState(ch, 'wake');
    await w(2000);
    btn.textContent = 'Done'; setState(ch, 'done'); await w(700);
    inst.classList.add('done'); setState(ch, 'working');
    await aim(tray, .5, .3, 1100);
    tray.classList.add('hot'); setState(ch, 'idle'); await w(300);
    panel.classList.add('on');
    { const [x, y] = rel(panel, desk, 0, 0); const left = x - ch.offsetWidth * 1.08; /* perch beside the panel, or above it on a phone, never on its title */
      await (left >= 4 ? aimFly(ch, left, y + 10, 700) : aimFly(ch, x + panel.offsetWidth * .5, y - ch.offsetHeight - 6, 700)); }
    setState(ch, 'listening');
    await w(1500);
    setState(ch, 'working');
    await aim(setBtn, .5, .5, 700);
    setBtn.classList.add('press'); await w(220); setBtn.classList.remove('press');
    panel.classList.remove('on'); setWin.classList.add('on');
    await perchSet(900);
    setState(ch, 'thinking'); await w(900);
    setState(ch, 'working'); await aim(ruPill, .86, .62, 800); /* the tip lands on the pill's edge, the word stays readable */
    ruPill.classList.add('on'); setState(ch, 'done'); await w(1200);
    await perchSet(800);
    setState(ch, 'idle');
    await w(3000);
    ch.style.opacity = '0'; await w(400);
  });
})();

/* ---------------------------------------------------------------
   8. Safety: it asks first and waits for a real click
---------------------------------------------------------------- */
(() => {
  const root = $('#askScene'); if (!root) return;
  const ch = $('#askCh'), card = $('#askCard'), send = $('#sendBtn'), res = $('#askRes');
  const yes = $('#askYes'), no = $('#askNo');
  const clock = makeClock(root);
  let answer = null, resolveAnswer = null;
  const ask = () => new Promise(r => { resolveAnswer = r; });
  yes.addEventListener('click', () => resolveAnswer && resolveAnswer('yes'));
  no.addEventListener('click', () => resolveAnswer && resolveAnswer('no'));
  loopForever(clock, async g => {
    const w = ms => clock.wait(ms, g);
    card.classList.remove('on'); send.classList.remove('hit', 'press', 'sent'); send.textContent = 'Send';
    res.textContent = 'Heffy will stop at Send and ask you here.';
    yes.disabled = no.disabled = true;
    setState(ch, 'working');
    placeAt(ch, root.clientWidth - ch.offsetWidth - 18, root.clientHeight * .06); /* the empty end of the To row */
    await w(900);
    const [x, y] = rel(send, root, 1, .5);
    await aimFly(ch, x + 2, y, 1100);
    send.classList.add('hit');
    setState(ch, 'waiting');
    await w(300);
    card.classList.add('on'); yes.disabled = no.disabled = false; res.textContent = 'Try it. This one is yours to click.';
    answer = await ask();
    resolveAnswer = null; yes.disabled = no.disabled = true;
    if (answer === 'yes') {
      setState(ch, 'working');
      await aimFly(ch, x - 24, y, 500);
      send.classList.add('press'); await w(160); send.classList.remove('press', 'hit'); send.classList.add('sent'); send.textContent = 'Sent';
      setState(ch, 'done'); res.textContent = 'Sent, because you clicked.';
    } else {
      send.classList.remove('hit');
      setState(ch, 'stopped'); res.textContent = 'Nothing was sent. It waits for you.';
    }
    await w(3600);
  });
})();

/* what Heffy sees */
(() => {
  const root = $('#sees'); if (!root) return;
  const stage = $('#seesStage'), tag = $('#seesTag'), tabs = $$('[role=tab]', root);
  let touched = false;
  const pick = (id) => {
    const it = id === 'v-it';
    stage.classList.toggle('it', it); tag.textContent = it ? 'What Heffy sees' : 'Your screen';
    tabs.forEach(t => { const on = t.id === id; t.setAttribute('aria-selected', on); t.tabIndex = on ? 0 : -1; });
  };
  tabs.forEach(t => t.addEventListener('click', () => { touched = true; pick(t.id); }));
  root.querySelector('.seg').addEventListener('keydown', e => {
    if (!['ArrowRight', 'ArrowLeft'].includes(e.key)) return;
    touched = true; const n = tabs.find(t => t.getAttribute('aria-selected') !== 'true'); n.focus(); pick(n.id);
  });
  const clock = makeClock(root);
  loopForever(clock, async g => {
    await clock.wait(2600, g); if (!touched) pick('v-you');
    await clock.wait(2200, g); if (!touched) pick('v-it');
  });
})();

/* ---------------------------------------------------------------
   9. CTA giant, nav
---------------------------------------------------------------- */
(() => {
  const giant = $('#giant'), btn = $('#ctaBtn'); if (!giant || !btn) return;
  btn.addEventListener('pointerenter', () => setState(giant, 'waiting'));
  btn.addEventListener('pointerleave', () => setState(giant, 'idle'));
  btn.addEventListener('focus', () => setState(giant, 'waiting'));
  btn.addEventListener('blur', () => setState(giant, 'idle'));
  btn.addEventListener('click', () => setState(giant, 'done'));
})();
/* model picker mock: one model in use at a time, like the app's Settings */
(() => {
  const rows = $$('#modelPicker .mp-r'); if (!rows.length) return;
  const mark = r0 => rows.forEach(r => {
    const on = r === r0; r.setAttribute('aria-checked', on ? 'true' : 'false'); r.tabIndex = on ? 0 : -1;
    r.querySelector('.mp-s').textContent = on ? 'In use' : r.dataset.kind === 'local' ? 'Ready' : 'Add key';
  });
  rows.forEach((r, i) => {
    r.addEventListener('click', () => mark(r));
    r.addEventListener('keydown', e => {
      const d = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key]; if (!d) return;
      e.preventDefault(); const n = rows[(i + d + rows.length) % rows.length]; n.focus(); mark(n);
    });
  });
  mark(rows.find(r => r.getAttribute('aria-checked') === 'true') || rows[0]);
})();
/* helpers for the layout variants in concepts4: they plug into this page and reuse the same characters and loops */
window.Heffy = { $, $$, RM, STATES, setState, paint, makeClock, loopForever, flyTo, aimFly, placeAt, rel, videoEl, loopById, PHONE };
/* GitHub stars: a live count from the public API, cached for an hour; without it the buttons just say Star */
(() => {
  const els = $$('[data-stars]'); if (!els.length) return;
  const show = n => {
    if (typeof n !== 'number' || n < 1) return;
    const t = n >= 1000 ? (n / 1000).toFixed(n >= 10000 ? 0 : 1).replace(/\.0$/, '') + 'k' : String(n);
    els.forEach(e => { e.lastElementChild.textContent = t; e.hidden = false; e.closest('a').setAttribute('aria-label', `Star Heffy on GitHub, ${n} stars so far`); });
  };
  const KEY = 'heffy-stars';
  try { const c = JSON.parse(localStorage.getItem(KEY) || 'null'); if (c && Date.now() - c.t < 36e5) return show(c.n); } catch (e) {}
  fetch('https://api.github.com/repos/arcticloud/heffy', { headers: { Accept: 'application/vnd.github+json' } })
    .then(r => r.ok ? r.json() : null)
    .then(j => { if (!j) return; show(j.stargazers_count); try { localStorage.setItem(KEY, JSON.stringify({ n: j.stargazers_count, t: Date.now() })); } catch (e) {} })
    .catch(() => {});
})();
(() => {
  const nav = $('#nav'), menu = $('#menu'), links = $('#navlinks');
  addEventListener('scroll', () => nav.classList.toggle('scrolled', scrollY > 8), { passive: true });
  menu.addEventListener('click', () => {
    const o = menu.getAttribute('aria-expanded') !== 'true';
    menu.setAttribute('aria-expanded', o); links.classList.toggle('open', o);
    menu.setAttribute('aria-label', o ? 'Close menu' : 'Open menu');
  });
  links.addEventListener('click', e => { if (e.target.closest('a')) { menu.setAttribute('aria-expanded', 'false'); links.classList.remove('open'); } });
})();
/* "Coming to Heffy": staggered reveal + light that follows the pointer on the glass rows */
(function(){
  var s=document.getElementById('soon'); if(!s) return;
  var RM=matchMedia('(prefers-reduced-motion: reduce)').matches;
  s.querySelectorAll('.fx .fx-g').forEach(function(g){
    g.querySelectorAll('.fx-gh,.fx-list li').forEach(function(el,i){ el.style.setProperty('--i',i); });
  });
  if(!RM && 'IntersectionObserver' in window){
    s.classList.add('so-js');
    var io=new IntersectionObserver(function(es){ es.forEach(function(e){ if(e.isIntersecting){ s.classList.add('so-in'); io.disconnect(); } }); },{threshold:.08});
    io.observe(s.querySelector('.fx'));
  }
  if(!RM && matchMedia('(hover:hover)').matches){
    s.addEventListener('pointermove',function(e){
      var el=e.target.closest&&e.target.closest('.fx-list li,.fx-gh'); if(!el) return;
      var r=el.getBoundingClientRect();
      el.style.setProperty('--mx',(e.clientX-r.left)+'px'); el.style.setProperty('--my',(e.clientY-r.top)+'px');
    },{passive:true});
  }
})();
})();
