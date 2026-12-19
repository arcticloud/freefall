/* Sections picked in round 4. They use the helpers app.js puts on window.Heffy. */

/* States: eight cards around the plane, autoplay with pause */
(() => {
const { $, setState, makeClock, loopForever } = window.Heffy;
const root = $('#stB'), ch = $('#stageCh'), wire = $('#obWire');
if (!root || root.dataset.on) return; root.dataset.on = '1';
const IC = {
  idle: '<path d="M19.5 14.5A8 8 0 1 1 9.5 4.5a6.3 6.3 0 0 0 10 10z"/>',
  wake: '<path d="M6 16v-5a6 6 0 0 1 12 0v5l1.5 2h-15zM10 20.5a2 2 0 0 0 4 0"/>',
  listening: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/>',
  thinking: '<path d="M4 5h16v11H9.5L5 20v-4H4z"/><circle class="f" cx="8.5" cy="10.5" r="1.2"/><circle class="f" cx="12" cy="10.5" r="1.2"/><circle class="f" cx="15.5" cy="10.5" r="1.2"/>',
  working: '<path d="M5 3.5l13 6.2-5.6 1.9-2 5.6z"/><path d="M13.5 13.5l5 5"/>',
  waiting: '<circle cx="12" cy="12" r="8.5"/><path d="M9.6 9.6a2.5 2.5 0 1 1 3.4 2.3c-.6.3-1 .8-1 1.5v.6"/><circle class="f" cx="12" cy="17" r="1"/>',
  done: '<circle cx="12" cy="12" r="8.5"/><path d="M8 12.3l2.7 2.7 5.3-5.6"/>',
  stopped: '<rect x="6" y="6" width="12" height="12" rx="2.5"/>',
};
const C = { idle: 'var(--slate)', wake: 'var(--kami)', listening: 'var(--kami)', thinking: 'var(--sky)', working: 'var(--kami)', waiting: 'var(--pollen)', done: 'var(--mint)', stopped: 'var(--berry)' };
const S = [
  ['idle', 'Idle', 'Rests in a corner', 'It rests in a corner of your screen until you need it.'],
  ['wake', 'Heard its name', 'Perks up at “Heffy”', 'Say “Heffy”, and it perks up.'],
  ['listening', 'Listening', 'Leans in while you talk', 'It leans in while you talk, and your words show up as you say them.'],
  ['thinking', 'Thinking', 'Works out the steps', 'It looks at your screen and works out the steps.'],
  ['working', 'Working', 'Flies to the button', 'It flies to the button and clicks, and you can watch every move.'],
  ['waiting', 'Waiting for you', 'Asks before risky steps', 'It stops and asks before it sends, deletes or pays for anything.'],
  ['done', 'Done', 'Tells you it’s finished', 'It tells you it’s finished, then flies back to its corner.'],
  ['stopped', 'Stopped', 'Halts on Esc twice', 'Press Esc twice, or say “Heffy, stop”, and everything halts.'],
];
const DUR = 3000, clock = makeClock(root), cards = [];
let i = 0;
S.forEach(([s, label, short], n) => {
  const b = document.createElement('button');
  b.type = 'button'; b.className = 'ob-card'; b.setAttribute('role', 'tab'); b.dataset.s = s; b.style.setProperty('--c', C[s]);
  b.innerHTML = `<span class="ob-ic" aria-hidden="true"><svg viewBox="0 0 24 24">${IC[s]}</svg></span><b>${label}</b><span class="d">${short}</span>`;
  b.addEventListener('click', () => { i = n; clock.gen++; });
  b.addEventListener('keydown', e => { const d = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key]; if (!d) return; e.preventDefault(); const k = (n + d + S.length) % S.length; cards[k].focus(); cards[k].click(); });
  (n < 4 ? $('#obL') : $('#obR')).appendChild(b); cards.push(b);
});
$('#obPP').addEventListener('click', () => {
  clock.paused = !clock.paused; root.classList.toggle('paused', clock.paused);
  $('#obPP span').textContent = clock.paused ? 'Play' : 'Pause';
});
/* a dotted line from the active card to the plane */
function drawWire() {
  const c = cards[i]; if (!c) return;
  const R = root.getBoundingClientRect(), a = c.getBoundingClientRect(), p = ch.getBoundingClientRect();
  const left = i < 4, x1 = (left ? a.right : a.left) - R.left, y1 = a.top + a.height / 2 - R.top;
  const x2 = p.left + p.width * (left ? .2 : .8) - R.left, y2 = p.top + p.height * .5 - R.top;
  const mx = (x1 + x2) / 2;
  wire.querySelector('path').setAttribute('d', `M${x1} ${y1} C ${mx} ${y1}, ${mx} ${y2}, ${x2} ${y2}`);
  const cc = wire.querySelector('circle'); cc.setAttribute('cx', x1); cc.setAttribute('cy', y1);
  wire.style.setProperty('--c', C[S[i][0]]);
}
addEventListener('resize', drawWire);
function show(n) {
  cards.forEach((b, k) => { b.setAttribute('aria-selected', k === n ? 'true' : 'false'); b.tabIndex = k === n ? 0 : -1; });
  $('#obCap').textContent = S[n][3];
  setState(ch, S[n][0]); drawWire();
}
loopForever(clock, async g => { show(i); await clock.wait(DUR, g); i = (i + 1) % S.length; });
})();

/* Who it is for: a list of situations and one big player */
(() => {
  const H = window.Heffy; if (!H) return;
  const CASES = [{"id": "office", "loop": "background", "file": "assets/loops/11-background", "who": "Running the office", "h": "The sales chart gets made while you keep typing.", "line": "You ask once, and Heffy builds the chart in Excel in the background, so you don’t have to stop writing.", "said": "Heffy, make a chart of the sales by month."}, {"id": "freelance", "loop": "invoices", "file": "assets/loops/02-invoices-to-anna", "who": "Freelancing", "h": "Last month’s invoices go to your client in one go.", "line": "Heffy finds the files and attaches them to an email, and it asks you before anything gets sent.", "said": "Heffy, find last month’s invoices and email them to Anna."}, {"id": "parent", "loop": "photos", "file": "assets/loops/12-rename-photos", "who": "Photos for your mum", "h": "Holiday photos named so your mum can find them.", "line": "Instead of IMG_4021, every photo gets the date it was taken, so the folder makes sense when you send it over.", "said": "Heffy, rename these photos by date."}, {"id": "jobs", "loop": "form", "file": "assets/loops/13-fill-form", "who": "Applying for jobs", "h": "Every application fills itself in from your CV.", "line": "Heffy copies your details into the right boxes. You check them and press Submit yourself.", "said": "Heffy, fill this form from my CV."}, {"id": "hands", "loop": "wake", "file": "assets/loops/04-wake-word", "who": "Hands full", "h": "Flour on your hands, and the recipe needs scrolling.", "line": "You say “Heffy” out loud and tell it what to do, so you never have to touch the keyboard.", "said": "Heffy, scroll down."}, {"id": "mouse", "loop": "excel", "file": "assets/loops/05-open-excel", "who": "When the mouse is hard", "h": "Open apps by asking, without aiming at tiny icons.", "line": "If a shaky hand or a sore wrist makes small buttons hard to hit, you just say what you want opened.", "said": "Heffy, open Excel."}];
  const root = document.getElementById('us'), list = document.getElementById('usList'), scr = document.getElementById('usScreen');
  if (!root || root.dataset.on) return; root.dataset.on = '1';
  const said = document.getElementById('usSaid'), line = document.getElementById('usLine'), pp = document.getElementById('usPP');
  let idx = 0, vid = null, onScreen = false, paused = false;
  const btns = CASES.map((c, i) => {
    const b = document.createElement('button');
    b.type = 'button'; b.className = 'us-b'; b.setAttribute('role', 'tab'); b.id = 'us-' + c.id; b.setAttribute('aria-controls', 'usPanel');
    b.innerHTML = `<span class="us-th" style="background-image:url(${c.file}-desk-poster.webp)"></span><span><b>${c.who}</b><small>${c.h}</small></span><span class="us-pr"><i></i></span>`;
    b.addEventListener('click', () => { paused = false; root.classList.remove('paused'); load(i, true); });
    b.addEventListener('keydown', e => { const d = e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : e.key === 'ArrowUp' || e.key === 'ArrowLeft' ? -1 : 0; if (d) { e.preventDefault(); load((idx + d + CASES.length) % CASES.length, true); btns[idx].focus(); } });
    list.appendChild(b); return b;
  });
  function play() { if (vid && onScreen && !paused && !H.RM) vid.play().catch(() => {}); else if (vid) vid.pause(); }
  function load(i, user) {
    idx = i; const c = CASES[i];
    btns.forEach((b, j) => { b.setAttribute('aria-selected', String(j === i)); b.tabIndex = j === i ? 0 : -1; b.querySelector('.us-pr i').style.width = '0'; });
    if (user && matchMedia('(max-width:860px)').matches) list.scrollTo({ left: btns[i].offsetLeft - 10, behavior: 'smooth' });
    root.querySelector('#usPanel').setAttribute('aria-labelledby', btns[i].id);
    said.textContent = '“' + c.said + '”'; line.textContent = c.line; document.getElementById('usN').textContent = (i + 1) + ' of ' + CASES.length;
    if (vid) vid.remove();
    vid = H.videoEl(c.file, c.who + ': a recording of Heffy doing it', false);
    vid.preload = 'auto'; scr.insertBefore(vid, pp);
    const bar = btns[i].querySelector('.us-pr i');
    vid.addEventListener('timeupdate', () => { if (vid.duration) bar.style.width = (vid.currentTime / vid.duration * 100) + '%'; });
    vid.addEventListener('ended', () => load((idx + 1) % CASES.length));
    play();
  }
  pp.addEventListener('click', () => { paused = !paused; root.classList.toggle('paused', paused); pp.setAttribute('aria-label', paused ? 'Play' : 'Pause'); play(); });
  new IntersectionObserver(es => { onScreen = es[0].isIntersecting; play(); }, { threshold: .3 }).observe(scr);
  load(0);
})();
