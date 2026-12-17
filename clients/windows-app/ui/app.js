// Heffy (Freefall for Windows): the panel, settings, history and onboarding pages.
// Plain modern JS, no build step. The shell posts {"type":"view", ...AppView,
// "ui": {...}}; the page posts UiAction JSON (contracts.rs) and a few ui_*
// messages of its own (src/ui/page.rs). Text from the view is only ever set
// with textContent; innerHTML is used for the static icons below.
'use strict';
(() => {
  const PAGE = document.documentElement.dataset.page;
  const WV = window.chrome && window.chrome.webview;
  // What changes the agent's own safety (settings, keys, mode, the screen
  // sharing consent) goes only from a person's own input event: never from
  // an event a script made (isTrusted false) or from no event at all.
  const GUARDED = new Set(['save_settings', 'save_key', 'delete_key', 'set_mode', 'accept_disclosure', 'wake_setup', 'check_stt']);
  const byPerson = () => { const e = window.event; return !!(e && e.isTrusted); };
  const post = (o) => { if (WV) WV.postMessage(o); else console.log('->', JSON.stringify(o)); };
  const send = (o) => {
    if (GUARDED.has(o.type) && !byPerson()) { post({ type: 'ui_error', message: 'ignored ' + o.type + ': not from a real click or key' }); return; }
    post(o);
  };
  const root = document.getElementById('app');
  const report = (m) => send({ type: 'ui_error', message: String(m).slice(0, 500) });
  window.addEventListener('error', (e) => report(e.message + ' at ' + e.lineno + ':' + e.colno));
  window.addEventListener('unhandledrejection', (e) => report(e.reason));
  let V = null;
  let painted = false;
  const updaters = [];
  const on = (fn) => { updaters.push(fn); if (V) fn(V); return fn; };
  function render() {
    for (const f of updaters) {
      try { f(V); } catch (e) { report(e && e.stack || e); }
    }
  }

  // ---------------------------------------------------------------- DOM

  function h(tag, props, ...kids) {
    const el = document.createElement(tag);
    if (props) {
      for (const [k, v] of Object.entries(props)) {
        if (v == null || v === false) continue;
        if (k === 'class') el.className = v;
        else if (k === 'text') el.textContent = v;
        else if (k === 'style') for (const [p, x] of Object.entries(v)) el.style.setProperty(p, x);
        else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
        else if (k === 'value') el.value = v;
        else el.setAttribute(k, v === true ? '' : v);
      }
    }
    for (const k of kids.flat(Infinity)) {
      if (k == null || k === false) continue;
      el.append(k instanceof Node ? k : document.createTextNode(String(k)));
    }
    return el;
  }
  const show = (el, yes) => el.classList.toggle('hidden', !yes);
  const setText = (el, t) => { if (el.textContent !== t) el.textContent = t; };

  const I = {
    gear: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3"><circle cx="8" cy="8" r="2.2"/><path d="M8 1.5v1.6M8 12.9v1.6M14.5 8h-1.6M3.1 8H1.5M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1M12.6 12.6l-1.1-1.1M4.5 4.5L3.4 3.4" stroke-linecap="round"/><circle cx="8" cy="8" r="4.6"/></svg>',
    mic: '<svg viewBox="0 0 16 16" fill="currentColor"><rect x="5.2" y="1.2" width="5.6" height="9" rx="2.8"/><path d="M3 7.6a5 5 0 0 0 10 0" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><path d="M8 12.6v2.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>',
    check: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5l3 3 6-7"/></svg>',
    x: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/></svg>',
    warn: '<svg viewBox="0 0 16 16"><path d="M7.13 2.2a1 1 0 0 1 1.74 0l5.9 10.3a1 1 0 0 1-.87 1.5H2.1a1 1 0 0 1-.87-1.5z" fill="currentColor"/><path d="M8 6v3.6" stroke="#1d1f26" stroke-width="1.6" stroke-linecap="round"/><circle cx="8" cy="11.6" r="0.95" fill="#1d1f26"/></svg>',
    keyboard: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3"><rect x="1.5" y="4" width="13" height="8.5" rx="1.8"/><path d="M4 7h.01M6.5 7h.01M9 7h.01M11.5 7h.01M5 9.8h6" stroke-linecap="round" stroke-width="1.6"/></svg>',
    info: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><circle cx="8" cy="8" r="6.3"/><path d="M8 7.3v4"/><circle cx="8" cy="4.9" r="0.4" fill="currentColor"/></svg>',
    cpu: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><rect x="4" y="4" width="8" height="8" rx="1.5"/><path d="M6.3 1.8V4M9.7 1.8V4M6.3 12v2.2M9.7 12v2.2M1.8 6.3H4M1.8 9.7H4M12 6.3h2.2M12 9.7h2.2" stroke-linecap="round"/></svg>',
    key: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><circle cx="5.3" cy="10.7" r="3"/><path d="M7.5 8.5l6-6M11.2 4.8l1.6 1.6M9.6 6.4l1.3 1.3"/></svg>',
    shield: '<svg viewBox="0 0 16 16" fill="currentColor"><path d="M8 1.3l5.4 2v4.3c0 3.2-2.3 6-5.4 7-3.1-1-5.4-3.8-5.4-7V3.3z"/></svg>',
    command: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><rect x="1.5" y="4.2" width="13" height="7.6" rx="1.8"/><path d="M4.2 8h7.6" stroke-linecap="round"/></svg>',
    search: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><circle cx="7" cy="7" r="4.6"/><path d="M10.5 10.5l3.6 3.6"/></svg>',
    play: '<svg viewBox="0 0 16 16" fill="currentColor"><path d="M4.5 2.8v10.4c0 .6.7 1 1.2.6l8-5.2a.7.7 0 0 0 0-1.2l-8-5.2c-.5-.4-1.2 0-1.2.6z"/></svg>',
    back: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M10 3L5 8l5 5"/></svg>',
    download: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2v8.5M4.5 7.3L8 10.8l3.5-3.5M2.5 13.5h11"/></svg>',
    monitor: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5"><rect x="1.5" y="2.3" width="13" height="9" rx="1.6"/><path d="M5.5 14h5M8 11.3V14" stroke-linecap="round"/></svg>',
    hand: '<svg viewBox="0 0 16 16" fill="currentColor"><path d="M5.6 2.2c.6 0 1 .4 1 1V7h.6V2.1c0-.6.4-1 1-1s1 .4 1 1V7h.6V2.9c0-.6.4-1 1-1s1 .4 1 1V8l.6-1c.3-.5 1-.7 1.5-.4.5.3.6.9.3 1.4l-2.3 4.2A4.5 4.5 0 0 1 9 14.8H8a4 4 0 0 1-4-4V3.2c0-.6.4-1 1-1z"/></svg>',
    lock: '<svg viewBox="0 0 16 16" fill="currentColor"><path d="M4.5 7V5.2a3.5 3.5 0 0 1 7 0V7h.3c.7 0 1.2.5 1.2 1.2v5c0 .7-.5 1.3-1.2 1.3H4.2c-.7 0-1.2-.6-1.2-1.3v-5C3 7.5 3.5 7 4.2 7zm1.6 0h3.8V5.2a1.9 1.9 0 0 0-3.8 0z"/></svg>',
    clock: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><circle cx="8" cy="8" r="6.2"/><path d="M8 4.6V8l2.3 1.6"/></svg>',
    eye: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8 12.1 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/></svg>',
    arrow: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8h10M9 4l4 4-4 4"/></svg>',
    ext: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M9 2.5h4.5V7M13.5 2.5L7.5 8.5M12 10v2.5c0 .6-.4 1-1 1H3.5c-.6 0-1-.4-1-1V5c0-.6.4-1 1-1H6"/></svg>',
  };
  const icon = (name, cls) => {
    const s = h('span', { class: 'icon' + (cls ? ' ' + cls : ''), 'aria-hidden': 'true' });
    s.innerHTML = I[name] || '';
    return s;
  };
  let dropSeq = 0;
  function drop(size) {
    const id = 'dg' + (++dropSeq);
    const s = h('span', { class: 'drop', 'aria-hidden': 'true', style: { width: size + 'px', height: size + 'px' } });
    s.innerHTML = '<svg viewBox="0 0 64 64" width="' + size + '" height="' + size + '"><defs><linearGradient id="' + id + '" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#ff9a6a"/><stop offset=".55" stop-color="#ff6a35"/><stop offset="1" stop-color="#e8532b"/></linearGradient></defs><path d="M6 4 L44 15 C55 18 62 28 62 38 C62 52 51 62 38 62 C27 62 18 55 15 45 Z" fill="url(#' + id + ')"/><ellipse cx="33" cy="27" rx="9" ry="5.5" transform="rotate(-40 33 27)" fill="#fff" fill-opacity=".35"/></svg>';
    return s;
  }

  // ---------------------------------------------------------------- words

  const NAMES = {
    0x08: 'Backspace', 0x09: 'Tab', 0x0D: 'Enter', 0x13: 'Pause', 0x14: 'Caps Lock', 0x1B: 'Esc', 0x20: 'Space',
    0x21: 'Page Up', 0x22: 'Page Down', 0x23: 'End', 0x24: 'Home', 0x25: 'Left', 0x26: 'Up', 0x27: 'Right', 0x28: 'Down',
    0x2C: 'Print Screen', 0x2D: 'Insert', 0x2E: 'Delete', 0x6A: 'Num *', 0x6B: 'Num +', 0x6D: 'Num -', 0x6E: 'Num .',
    0x6F: 'Num /', 0x91: 'Scroll Lock', 0xBA: ';', 0xBB: '=', 0xBC: ',', 0xBD: '-', 0xBE: '.', 0xBF: '/', 0xC0: '`',
    0xDB: '[', 0xDC: '\\', 0xDD: ']', 0xDE: "'",
  };
  function keyName(vk) {
    if ((vk >= 0x30 && vk <= 0x39) || (vk >= 0x41 && vk <= 0x5A)) return String.fromCharCode(vk);
    if (vk >= 0x60 && vk <= 0x69) return 'Num ' + (vk - 0x60);
    if (vk >= 0x70 && vk <= 0x87) return 'F' + (vk - 0x6F);
    return NAMES[vk] || null;
  }
  const MODIFIER_VKS = [16, 17, 18, 91, 92, 160, 161, 162, 163, 164, 165];
  function shortcutParts(s) {
    if (!s) return [];
    const p = [];
    if (s.win) p.push('Win');
    if (s.ctrl) p.push('Ctrl');
    if (s.alt) p.push('Alt');
    if (s.shift) p.push('Shift');
    if (s.vk) p.push(keyName(s.vk) || ('Key ' + s.vk));
    return p;
  }
  const fmtShortcut = (s) => shortcutParts(s).join('+');
  const sameShortcut = (a, b) => a && b && a.vk === b.vk && !!a.ctrl === !!b.ctrl && !!a.shift === !!b.shift && !!a.alt === !!b.alt && !!a.win === !!b.win;
  function partsOf(text) {
    const out = [];
    for (const p of String(text || '').split('+')) {
      if (p === '' && out.length) out[out.length - 1] += '+';
      else out.push(p);
    }
    return out.filter((x) => x !== '');
  }
  function keycaps(parts, cls) {
    const el = h('span', { class: 'keys' });
    parts.forEach((p, i) => {
      if (i) el.append(h('span', { class: 'plus' }, '+'));
      el.append(h('span', { class: 'keycap' + (cls ? ' ' + cls : '') }, p));
    });
    return el;
  }

  const MODES = [
    { v: 'dry-run', t: 'Dry-run', note: 'Shows what it would do. Nothing is clicked.' },
    { v: 'background', t: 'Background', note: 'Acts in your apps while you keep working. Your pointer stays put.' },
    { v: 'drive', t: 'Drive', note: 'Uses your real mouse and keyboard. Move to take over.' },
    { v: 'guide', t: 'Guide', note: 'Explains, points and draws. You do the clicking; it never acts.' },
  ];
  const PROVIDERS = [
    { v: 'openrouter', t: 'OpenRouter', model: 'google/gemini-3.1-flash-lite', key: 'OPENROUTER_API_KEY', url: 'https://openrouter.ai/keys', host: 'openrouter.ai/keys', co: 'OpenRouter', d: 'One key, many models' },
    { v: 'openai', t: 'OpenAI', model: 'gpt-6-luna', key: 'OPENAI_API_KEY', url: 'https://platform.openai.com/api-keys', host: 'platform.openai.com', co: 'OpenAI', d: 'GPT models' },
    { v: 'anthropic', t: 'Anthropic', model: 'claude-haiku-5-5', key: 'ANTHROPIC_API_KEY', url: 'https://console.anthropic.com/settings/keys', host: 'console.anthropic.com', co: 'Anthropic', d: 'Claude models' },
    { v: 'gemini', t: 'Gemini', model: 'gemini-3.1-flash-lite', key: 'GEMINI_API_KEY', url: 'https://aistudio.google.com/apikey', host: 'aistudio.google.com', co: 'Google', d: 'Google AI Studio' },
    { v: 'deepseek', t: 'DeepSeek', model: 'deepseek-flash', key: 'DEEPSEEK_API_KEY', url: 'https://platform.deepseek.com/api_keys', host: 'platform.deepseek.com', co: 'DeepSeek', d: 'DeepSeek models' },
    { v: 'ollama', t: 'Ollama', model: 'qwen2.5vl:7b', key: null, url: 'https://ollama.com/download', host: 'ollama.com', co: null, d: 'On this PC, no key' },
    { v: 'lmstudio', t: 'LM Studio', model: 'qwen2.5-vl-7b-instruct', key: null, url: 'https://lmstudio.ai', host: 'lmstudio.ai', co: null, d: 'On this PC, no key' },
  ];
  const KEY_NAMES = { OPENROUTER_API_KEY: 'OpenRouter', OPENAI_API_KEY: 'OpenAI', ANTHROPIC_API_KEY: 'Anthropic', GEMINI_API_KEY: 'Gemini', DEEPSEEK_API_KEY: 'DeepSeek' };
  const LANGUAGES = [
    ['auto', 'Detect automatically'], ['en', 'English'], ['es', 'Spanish'], ['fr', 'French'], ['de', 'German'],
    ['pt', 'Portuguese (Brazil)'], ['ar', 'Arabic'], ['hi', 'Hindi'], ['zh', 'Chinese'], ['ja', 'Japanese'], ['ko', 'Korean'], ['ru', 'Russian'],
  ];
  const CLOUD_VOICES = ['alloy', 'ash', 'ballad', 'coral', 'echo', 'sage', 'shimmer', 'verse'];
  const LIVE = [['gemini-live:gemini-4-live', 'Gemini Live'], ['openai-realtime:gpt-realtime', 'OpenAI Realtime']];
  const INSTANT = ['scroll down', 'next tab', 'zoom in', 'open Edge', 'again'];

  const providerOf = (spec) => {
    const i = String(spec || '').indexOf(':');
    const vendor = i < 0 ? spec : spec.slice(0, i);
    return { vendor, model: i < 0 ? '' : spec.slice(i + 1), preset: PROVIDERS.find((p) => p.v === vendor) || null };
  };
  function speechName(spec) {
    const m = ((V && V.speech_models) || []).find((x) => x.spec === spec);
    if (m && m.name) return m.name;
    const [k, v] = String(spec).split(':');
    if (k === 'parakeet') return 'Parakeet ' + (v || '');
    if (k === 'whisper') return 'Whisper ' + String(v || '');
    return spec;
  }
  function speechNote(spec) {
    const m = ((V && V.speech_models) || []).find((x) => x.spec === spec);
    if (m && m.note) return m.note.replace(/\.$/, '');
    return 'Speech to text on this PC';
  }
  const sizeText = (mb) => mb ? (mb >= 1000 ? (mb / 1000).toFixed(1) + ' GB' : Math.round(mb) + ' MB') : '';
  // Another model is being downloaded or removed: one at a time.
  const wakeModel = (v) => (v.wake && v.wake.model) || {};
  const modelsBusy = (v) => (v.speech_models || []).concat([wakeModel(v)]).some((m) => m.progress != null || m.removing);
  // S22: who gets the audio after the name, and the speech model on this PC
  // to use instead when it goes to a cloud service.
  function wakeAudio(v) {
    const w = (v && v.wake) || {};
    if (!w.audio_to) return null;
    const offer = w.local_offer && ((v.speech_models || []).find((m) => m.spec === w.local_offer) || { name: w.local_offer });
    return h('div', { class: 'wake-audio' + (w.cloud ? ' cloud' : '') }, h('span', null, w.audio_to),
      offer ? button('Use ' + offer.name + ' on this PC instead', 'small', () => save({ voice_local: true, speech_model: w.local_offer })) : null);
  }
  const WAKE_LINE = 'Say \u201CHeffy, open the browser\u201D. A small model on this PC listens for the name, and nothing leaves your computer until you say it.';
  // Everyday words a name may not be made of alone (S24): wake.COMMON_WORDS in the brain.
  const WAKE_COMMON = new Set(['hey', 'hello', 'hiya', 'yes', 'yeah', 'yep', 'yup', 'nope', 'okay', 'alright', 'sure', 'fine', 'good', 'great', 'cool', 'right', 'well', 'stop', 'wait', 'cancel', 'please', 'thanks', 'sorry', 'what', 'why', 'who', 'how', 'where', 'when', 'the', 'and', 'you', 'your', 'this', 'that', 'then', 'there', 'here', 'now', 'just', 'like', 'really', 'maybe', 'not', 'but', 'for', 'all', 'one', 'two', '\u043D\u0435\u0442', '\u0432\u043E\u0442', '\u0442\u0430\u043A', '\u044D\u0442\u043E', '\u043A\u0430\u043A', '\u0447\u0442\u043E', '\u0433\u0434\u0435', '\u043A\u0442\u043E', '\u0442\u0430\u043C', '\u0442\u0443\u0442', '\u0443\u0436\u0435', '\u0435\u0449\u0435', '\u0435\u0449\u0451', '\u043F\u0440\u0438\u0432\u0435\u0442', '\u043F\u043E\u043A\u0430', '\u043E\u043A\u0435\u0439', '\u0430\u0433\u0430', '\u0443\u0433\u0443', '\u0441\u0442\u043E\u043F', '\u0430\u043B\u043B\u043E', '\u0441\u043B\u0443\u0448\u0430\u0439', '\u0441\u043F\u0430\u0441\u0438\u0431\u043E', '\u043F\u043E\u0436\u0430\u043B\u0443\u0439\u0441\u0442\u0430', '\u0434\u0430\u0432\u0430\u0439', '\u043B\u0430\u0434\u043D\u043E', '\u0445\u043E\u0440\u043E\u0448\u043E', '\u043F\u043E\u043D\u044F\u0442\u043D\u043E', '\u043A\u043E\u0440\u043E\u0447\u0435', '\u0431\u043B\u0438\u043D', '\u043C\u043D\u0435', '\u043C\u0435\u043D\u044F', '\u0442\u0435\u0431\u044F', '\u0435\u0433\u043E', '\u043E\u043D\u0430', '\u043E\u043D\u0438', '\u043D\u0430\u0434\u043E', '\u043C\u043E\u0436\u043D\u043E', '\u043D\u0443\u0436\u043D\u043E', '\u0441\u0435\u0439\u0447\u0430\u0441', '\u043F\u043E\u0442\u043E\u043C', '\u0442\u043E\u0436\u0435', '\u043F\u0440\u043E\u0441\u0442\u043E', '\u043E\u0447\u0435\u043D\u044C', '\u0437\u0434\u0435\u0441\u044C', '\u0438\u0437\u0432\u0438\u043D\u0438']);
  // The name as the brain takes it (contracts.rs check_wake_word).
  function checkWakeWord(word) {
    const w = String(word || '').trim().split(/\s+/).filter(Boolean).join(' ');
    const letters = [...w].filter((c) => /\p{L}/u.test(c)).length;
    if (letters < 3 || letters > 20) return { err: 'The name needs 3 to 20 letters.' };
    const parts = w.split(/[ -]/);
    const all = (re) => parts.every((p) => p && re.test(p));
    if (!(all(/^[A-Za-z]+$/) || all(/^[\u0410-\u044F\u0401\u0451]+$/))) return { err: 'Use only Latin or only Cyrillic letters, with a space or hyphen between words.' };
    if (!/[AEIOUYaeiouy\u0410\u0415\u0401\u0418\u041E\u0423\u042B\u042D\u042E\u042F\u0430\u0435\u0451\u0438\u043E\u0443\u044B\u044D\u044E\u044F]/.test(w)) return { err: 'The name needs a vowel, or Heffy cannot hear it.' };
    if (parts.every((p) => WAKE_COMMON.has(p.toLowerCase()))) return { err: 'That word comes up in everyday speech, so Heffy would wake all the time. Pick a name people rarely say.' };
    return { w };
  }
  function listWords(a) {
    if (a.length <= 1) return a.join('');
    return a.slice(0, -1).join(', ') + ' and ' + a[a.length - 1];
  }
  function recipients(s, live) {
    const out = [];
    const add = (c) => { if (c && !out.includes(c)) out.push(c); };
    add(providerOf(s.provider).preset ? providerOf(s.provider).preset.co : (providerOf(s.provider).vendor === 'fake' ? null : providerOf(s.provider).vendor));
    if (!s.voice_local) {
      // Where the voice goes: the speech-to-text service picked in Settings > Voice.
      const sv = sttVendor(s.stt);
      const svc = STT_SERVICES.find((x) => x.v === sv);
      if (svc) add(svc.v === 'gemini' ? 'Google' : svc.t);
      else if (sv === CUSTOM_STT) add('your own speech server');
      else if (String(s.stt).startsWith('openai')) add('OpenAI');
    }
    if (live) add(String(s.live_provider).startsWith('gemini') ? 'Google' : 'OpenAI');
    return out;
  }
  function sendingText(v) {
    const s = v.settings;
    const r = recipients(s, v.live_on);
    const active = !!(v.task || v.listening || v.live_on);
    const stays = s.voice_local ? '; your voice stays on this PC' : '';
    if (s.capture_mode === 'private') {
      const app = s.private_app;
      if (!app) return 'Private mode: pick an app to share in Settings';
      if (!r.length) return 'Private: only ' + app + ', and it stays on this PC';
      return active ? 'Private: sending only ' + app + ' to ' + listWords(r) + stays
        : 'Private: ' + app + ' only, shared with ' + listWords(r) + ' when you ask' + stays;
    }
    if (!r.length) return 'Your screen, voice and app text stay on this PC';
    const what = s.voice_local ? 'your screen and app text' : 'your screen, voice and app text';
    return active ? 'Sending ' + what + ' to ' + listWords(r) + stays : 'Shared with ' + listWords(r) + ' when you ask: ' + what + stays;
  }

  const nowS = () => Date.now() / 1000;
  const pad = (n) => String(n).padStart(2, '0');
  const elapsed = (s) => Math.floor(s / 60) + ':' + pad(Math.floor(s % 60));
  function duration(s) {
    if (s < 10) return s.toFixed(1) + ' s';
    if (s < 60) return Math.round(s) + ' s';
    if (s < 3600) return Math.round(s / 60) + ' min';
    return Math.round(s / 3600) + ' h';
  }
  function ago(t) {
    const s = nowS() - t;
    if (s < 3600) return Math.max(1, Math.floor(s / 60)) + ' m';
    if (s < 86400) return Math.floor(s / 3600) + ' h';
    return new Date(t * 1000).toLocaleDateString(undefined, { weekday: 'short' });
  }
  const clock = (t) => new Date(t * 1000).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  function dayOf(t) {
    const d = new Date(t * 1000); const n = new Date();
    const start = new Date(n.getFullYear(), n.getMonth(), n.getDate()).getTime() / 1000;
    if (t >= start) return 'Today';
    if (t >= start - 86400) return 'Yesterday';
    return d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
  }
  const statusGlyph = (st) => (st === 'done' ? 'done' : st === 'working' || st === 'active' ? 'active' : 'failed');
  function glyph(kind) {
    const g = h('span', { class: 'glyph ' + kind, 'aria-hidden': 'true' });
    if (kind === 'done') g.innerHTML = I.check;
    if (kind === 'failed') g.innerHTML = I.x;
    return g;
  }
  const modeTitle = (m) => (MODES.find((x) => x.v === m) || { t: m }).t;

  // ---------------------------------------------------------------- controls

  function button(label, cls, onclick, attrs) {
    return h('button', Object.assign({ class: 'btn' + (cls ? ' ' + cls : ''), type: 'button', onclick }, attrs || {}), label);
  }
  function link(label, onclick, cls) {
    return h('button', { class: 'link' + (cls ? ' ' + cls : ''), type: 'button', onclick }, label);
  }
  function openUrl(url) { send({ type: 'ui_open_url', url }); }
  function switchEl(label, get, set, disabled) {
    const el = h('button', { class: 'switch', role: 'switch', type: 'button', 'aria-label': label, onclick: () => set(!get()) });
    on(() => {
      el.setAttribute('aria-checked', String(!!get()));
      el.disabled = !!(disabled && disabled());
    });
    return el;
  }
  function segments(label, options, get, set, isDisabled) {
    const el = h('div', { class: 'segments', role: 'radiogroup', 'aria-label': label });
    const btns = options.map((o) => {
      const b = h('button', { type: 'button', role: 'radio', title: o.note || null, onclick: () => { if (!b.disabled) set(o.v); } }, o.t);
      el.append(b);
      return b;
    });
    on(() => {
      const cur = get();
      btns.forEach((b, i) => {
        b.setAttribute('aria-checked', String(options[i].v === cur));
        b.disabled = !!(isDisabled && isDisabled(options[i].v));
        b.title = b.disabled ? (options[i].off || 'Turn on Allow Drive mode in Settings first') : (options[i].note || '');
      });
    });
    return el;
  }
  function selectEl(label, optionsFn, get, set, cls) {
    const el = h('select', { class: 'field' + (cls ? ' ' + cls : ''), 'aria-label': label, onchange: () => set(el.value) });
    let sig = '';
    on(() => {
      const opts = optionsFn();
      const s = JSON.stringify(opts);
      if (s !== sig) {
        sig = s;
        el.replaceChildren(...opts.map(([v, t]) => h('option', { value: v }, t)));
      }
      const v = get();
      if (document.activeElement !== el && el.value !== v) el.value = v;
    });
    return el;
  }
  function textField(label, get, set, attrs) {
    const el = h('input', Object.assign({ class: 'field', type: 'text', spellcheck: 'false', 'aria-label': label }, attrs || {}));
    el.addEventListener('change', () => set(el.value.trim()));
    el.addEventListener('keydown', (e) => { if (e.key === 'Enter') el.blur(); });
    on(() => { if (document.activeElement !== el) el.value = get() || ''; });
    return el;
  }

  // Settings edits: a local copy, saved whole on every change.
  let DRAFT = null;
  const S = () => DRAFT || (V && V.settings) || {};
  function save(patch) {
    DRAFT = Object.assign({}, S(), patch);
    send({ type: 'save_settings', settings: DRAFT });
    render();
  }

  function row(title, desc, ctl, opts) {
    const lbl = h('div', { class: 'lbl' }, h('div', { class: 't' }, title), desc ? h('div', { class: 'd' }, desc) : null);
    return h('div', { class: 'r' + (opts && opts.cls ? ' ' + opts.cls : '') }, lbl, ctl ? h('div', { class: 'ctl' }, ctl) : null);
  }
  function toggleRow(title, desc, key, disabled) {
    const r = row(title, desc, switchEl(title, () => S()[key], (v) => save({ [key]: v }), disabled));
    if (disabled) on(() => r.classList.toggle('disabled', !!disabled()));
    return r;
  }
  function group(title, ...rows) {
    return h('div', { class: 'group' }, title ? h('h3', null, title) : null, h('div', { class: 'rows' }, rows));
  }

  // ---------------------------------------------------------------- Panel

  function Panel() {
    const statusDot = h('span', { class: 'dot' });
    const statusText = h('span');
    const status = h('div', { class: 'p-status', role: 'status' }, statusDot, statusText);
    const head = h('div', { class: 'p-head' }, drop(18), h('span', { class: 'name' }, 'Heffy'), status,
      h('button', { class: 'iconbtn', type: 'button', title: 'Settings', 'aria-label': 'Settings', onclick: () => send({ type: 'open_settings' }) }, icon('gear')));

    const probIcon = h('span');
    const probText = h('p', { class: 'sel' });
    const retry = link('Retry', () => send({ type: 'retry_brain' }), 'accent');
    const problem = h('div', { class: 'p-problem', role: 'alert' }, probIcon, h('div', { class: 'grow' }, probText), retry);

    const sendingText_ = h('span');
    const sending = h('div', { class: 'p-sending' }, h('span', { class: 'dot' }), sendingText_);
    // S20: the microphone is open for the wake word. Shown whatever else
    // the panel shows (a task, a question), like the red dot in the tray.
    const wakeMicText = h('span');
    const wakeMic = h('div', { class: 'p-wakemic', role: 'status' }, icon('mic'), wakeMicText);

    const input = h('input', { type: 'text', placeholder: 'Ask Heffy to do something', 'aria-label': 'Ask Heffy', spellcheck: 'false', autocomplete: 'off' });
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && input.value.trim()) {
        send({ type: 'ask', text: input.value.trim() });
        input.value = '';
      }
    });
    const ring = h('span', { class: 'ring' });
    const mic = h('button', { class: 'mic', type: 'button', 'aria-label': 'Talk' }, icon('mic'), ring);
    // Click and hold talks, like the talk keys.
    let holding = false;
    mic.addEventListener('pointerdown', (e) => { holding = true; mic.setPointerCapture(e.pointerId); send({ type: 'talk_down' }); });
    const release = () => { if (holding) { holding = false; send({ type: 'talk_up' }); } };
    mic.addEventListener('pointerup', release);
    mic.addEventListener('pointercancel', release);
    const askKeys = h('span');
    const ask = h('div', { class: 'ask' }, mic, input, askKeys);

    const hintKeys = h('span');
    const instant = h('span', { class: 'instant', title: 'Instant commands need no model: ' + INSTANT.join(', ') }, 'Instant: \u201Cscroll down\u201D');
    const hint = h('div', { class: 'p-hint' }, 'Hold', hintKeys, 'to talk from any app', instant);
    const heardText = h('q');
    const heard = h('div', { class: 'p-heard' }, 'Heard', heardText);
    const notices = h('div');

    const liveText = h('div', { class: 'd ell' });
    const live = h('div', { class: 'p-live' }, h('span', { class: 'dot' }),
      h('div', { class: 'grow' }, h('div', { class: 't' }, 'Live'), liveText),
      switchEl('Live mode', () => V.live_on, (v) => send({ type: 'live', on: v })));
    const modeSeg = segments('Mode', MODES, () => V.mode, (m) => send({ type: 'set_mode', mode: m }), (m) => m === 'drive' && !V.settings.drive_consent);
    const modeNote = h('div', { class: 'p-mode-note' });
    // A confirmation the brain waits for, as on the overlay's pill. Only a
    // click from the mouse answers: a synthetic event is reported as such
    // and ignored, a key on a focused button does nothing (the buttons take
    // no focus), and the shell checks the click was not posted by a program.
    const RING = 2 * Math.PI * 10;
    const cRing = h('span', { class: 'c-ring', 'aria-hidden': 'true' });
    cRing.innerHTML = '<svg viewBox="0 0 24 24"><circle class="bg" cx="12" cy="12" r="10"/><circle class="arc" cx="12" cy="12" r="10"/></svg>';
    const cArc = cRing.querySelector('.arc');
    cArc.style.strokeDasharray = RING.toFixed(2);
    const cSecs = h('span', { class: 'n' });
    cRing.append(cSecs);
    const cSummary = h('div', { class: 'c-sum sel' });
    // N4: the whole text the question clipped (a long typed text, the line a
    // terminal runs), as text, scrolling, its lines kept.
    const cDetail = h('div', { class: 'c-detail sel', 'aria-label': 'The whole text' });
    // Start the reading interval after the browser has had a paint. A
    // different question or a reopened panel needs its own full interval.
    let generation = 0, readyAt = Infinity, cardKey;
    function settleCards() {
      const current = ++generation;
      readyAt = Infinity;
      requestAnimationFrame(() => requestAnimationFrame(() => {
        if (current === generation && !document.hidden) readyAt = performance.now() + 1240;
      }));
    }
    window.addEventListener('ff-shown', settleCards);
    document.addEventListener('visibilitychange', settleCards);
    const answerButton = (label, cls, action) => {
      const b = h('button', { class: 'btn small ' + cls, type: 'button', tabindex: '-1' }, label);
      let down, up;
      const mouse = e => e.isTrusted && e.isPrimary && e.pointerType === 'mouse' && e.button === 0;
      const point = e => [e.clientX / window.innerWidth, e.clientY / window.innerHeight];
      b.addEventListener('mousedown', (e) => e.preventDefault());
      b.addEventListener('pointerdown', e => {
        down = up = null;
        if (!mouse(e) || document.hidden || e.timeStamp < readyAt) return;
        down = { generation, id: e.pointerId, point: point(e) };
      });
      b.addEventListener('pointercancel', () => { down = up = null; });
      b.addEventListener('pointerup', e => {
        up = mouse(e) && down && e.pointerId === down.id ? point(e) : null;
      });
      b.addEventListener('click', (e) => {
        const press = down, release = up;
        down = up = null;
        if (!press || !release || press.generation !== generation || document.hidden ||
            !e.isTrusted || e.detail !== 1 || e.button !== 0 || e.pointerType !== 'mouse') return;
        const reply = action();
        if (reply) send({ ...reply, injected: false, points: [...press.point, ...release] });
      });
      return b;
    };
    const cBtn = (label, ok, cls) => answerButton(label, cls,
      () => V && V.confirm && ({ type: 'confirm_reply', id: V.confirm.id, ok }));
    const confirmCard = h('div', { class: 'p-confirm', role: 'alertdialog', 'aria-label': 'Heffy asks first' },
      h('div', { class: 'c-top' }, cRing, h('div', { class: 'grow' }, h('div', { class: 'c-head' }, 'Heffy asks first'), cSummary, cDetail)),
      h('div', { class: 'c-actions' }, h('span', { class: 'c-note' }, 'No answer counts as No.'),
        cBtn('No', false, 'no'), cBtn('Yes', true, 'yes')));
    let cState = { id: null, total: 1, deadline: 0 };
    function drawConfirm() {
      const left = Math.max(0, cState.deadline - nowS());
      setText(cSecs, String(Math.ceil(left)));
      cArc.style.strokeDashoffset = (RING * (1 - Math.min(1, left / cState.total))).toFixed(2);
    }

    // U3-2: Heffy could not read its protected copy of the safety settings.
    // It runs with the safer values and asks; only a click from the mouse
    // answers, as on the confirmation card.
    const aReason = h('div', { class: 'c-sum' });
    const aList = h('div', { class: 'a-list' });
    const aBtn = (label, keep, cls) => answerButton(label, cls,
      () => V && V.settings_ask && ({ type: 'settings_answer', keep }));
    const askCard = h('div', { class: 'p-confirm', role: 'alertdialog', 'aria-label': 'Keep the settings from the file?' },
      h('div', { class: 'grow' }, h('div', { class: 'c-head' }, 'Keep the settings from your settings file?'), aReason,
        h('div', { class: 'c-note' }, 'Until you choose, Heffy uses the safer values on the right. Keep them only if you set these values yourself.'), aList),
      h('div', { class: 'c-actions' }, aBtn('Use the safer values', false, 'yes'), aBtn('Keep the file\u2019s values', true, 'no')));

    const top = h('div', { class: 'p-top' }, head, wakeMic, problem, askCard, confirmCard, sending, ask, hint, heard, notices, live, h('div', { class: 'p-mode' }, modeSeg), modeNote);

    // Activity: the answer, the task, Recent.
    const answerText = h('div', { class: 'answer-text sel' });
    const copied = h('span', { class: 'note' });
    const answer = h('section', { class: 'p-sec' },
      h('div', { class: 'sec-head' }, h('span', { title: 'Written by the AI model, not by Heffy' }, 'Answer from the AI model'), link('Dismiss', () => send({ type: 'dismiss_answer' }))),
      h('div', { class: 'card' }, answerText, h('div', { class: 'answer-actions' },
        button('Copy', 'small', () => { send({ type: 'copy_answer' }); setText(copied, 'Copied'); setTimeout(() => setText(copied, ''), 1600); }),
        button('Insert', 'small', () => send({ type: 'insert_answer' }), { title: 'Types the answer into the field you were in, through the safety checks, in the current mode.' }),
        copied)));

    const nowTitle = h('div', { class: 'title grow ell' });
    const nowTime = h('span', { class: 'mono' });
    const steps = h('div', { class: 'steps' });
    const now = h('section', { class: 'p-sec' },
      h('div', { class: 'sec-head' }, h('span', null, 'Now')),
      h('div', { class: 'card' },
        h('div', { class: 'now-head' }, nowTitle, nowTime,
          h('button', { class: 'stop', type: 'button', 'aria-label': 'Stop task', onclick: () => send({ type: 'stop' }) }, h('i'), 'Stop')),
        steps));

    const recentList = h('div');
    const recent = h('section', { class: 'p-sec' },
      h('div', { class: 'sec-head' }, h('span', null, 'Recent'), link('See all', () => send({ type: 'open_history' }))),
      recentList);
    const actInner = h('div', null, answer, now, recent);
    const activity = h('div', { class: 'p-activity' }, actInner);
    const foot = h('div', { class: 'p-foot' },
      link('History', () => send({ type: 'open_history' })),
      link('Settings', () => send({ type: 'open_settings' })),
      h('span', { class: 'grow' }),
      link('Quit', () => send({ type: 'quit' })));
    const panel = h('div', { class: 'panel' }, top, activity, foot);
    root.append(panel);

    // Steps seen for the current task (the view carries the latest only).
    let log = { id: null, steps: [], waitFrom: 0 };
    function trackSteps(t, waiting) {
      if (!t) { log = { id: null, steps: [], waitFrom: 0 }; return; }
      if (t.id !== log.id) log = { id: t.id, steps: [], waitFrom: 0 };
      const last = log.steps[log.steps.length - 1];
      if (t.step && (!last || last.text !== t.step)) {
        if (last) last.t1 = nowS();
        log.steps.push({ text: t.step, t0: nowS(), t1: 0 });
        log.waitFrom = 0;
      }
      if (waiting && !log.waitFrom) log.waitFrom = nowS();
      if (!waiting) log.waitFrom = 0;
    }
    function drawSteps() {
      const v = V;
      const t = v.task;
      if (!t) return;
      setText(nowTime, elapsed(Math.max(0, nowS() - t.started_at)));
      const waiting = t.status === 'waiting' || v.buddy === 'waiting';
      const shown = log.steps.slice(-5);
      const rows = shown.map((s, i) => {
        const last = i === shown.length - 1;
        const kind = !last ? 'done' : waiting ? 'waiting' : 'active';
        let when = '';
        if (kind === 'done') when = ((s.t1 - s.t0) || 0).toFixed(1) + ' s';
        if (kind === 'waiting') when = 'in ' + Math.max(0, Math.ceil(v.settings.countdown - (nowS() - log.waitFrom))) + ' s';
        return h('div', { class: 'step ' + kind }, glyph(kind), h('span', { class: 't' }, s.text), h('span', { class: 'when' }, when));
      });
      steps.replaceChildren(...rows);
    }

    on((v) => {
      const b = v.brain || {};
      const ready = b.state === 'ready';
      let word, color, pulse = false;
      if (!ready) {
        word = { starting: 'Starting', foreign: 'Port busy', failed: 'Not running', stopped: 'Stopped' }[b.state] || 'Not connected';
        color = b.state === 'starting' || b.state === 'foreign' ? 'var(--hold)' : b.state === 'stopped' ? 'var(--ink3)' : 'var(--cutaway)';
        pulse = b.state === 'starting';
      } else if (!v.label || v.buddy === 'idle') {
        word = 'Ready'; color = 'var(--landed)';
      } else {
        word = v.label;
        color = { waiting: 'var(--hold)', paused: 'var(--hold)', error: 'var(--cutaway)', done: 'var(--landed)' }[v.buddy] || 'var(--canopy)';
        pulse = ['listening', 'thinking', 'working'].includes(v.buddy);
      }
      setText(statusText, word);
      statusDot.style.background = color;
      statusDot.classList.toggle('pulse', pulse);

      const wk = v.wake || {};
      show(wakeMic, !!wk.listening);
      setText(wakeMicText, wk.heard ? 'Microphone on: heard the name, listening to the request.'
        : 'Microphone on: listening for \u201C' + ((v.settings && v.settings.wake_word) || 'Heffy') + '\u201D.');

      // S7b: a brain Heffy did not start cannot prove whose it is.
      const unverified = ready && !!v.brain_unverified;
      show(problem, !ready || unverified);
      if (unverified) {
        problem.classList.toggle('starting', false);
        probIcon.className = '';
        probIcon.replaceChildren(icon('warn'));
        setText(probText, b.detail || 'Not verified: Heffy did not start this brain.');
        show(retry, false);
      }
      if (!ready) {
        const starting = b.state === 'starting';
        problem.classList.toggle('starting', starting);
        probIcon.replaceWith(probIcon);
        probIcon.className = starting ? 'spinner' : '';
        probIcon.replaceChildren(starting ? '' : icon('warn'));
        setText(probText, b.detail || (starting ? 'Starting the brain on this PC' : 'The brain is not running.'));
        show(retry, !starting);
      }
      const sa = v.settings_ask;
      show(askCard, !!sa);
      if (sa) {
        setText(aReason, sa.reason);
        const sig = JSON.stringify(sa.changes);
        if (aList.dataset.k !== sig) {
          aList.dataset.k = sig;
          aList.replaceChildren(...sa.changes.map(([n, f, w]) => h('div', { class: 'a-row' },
            h('span', { class: 'a-name' }, n), h('span', { class: 'a-file' }, f), h('span', { class: 'a-now' }, '\u2192 ' + w))));
        }
      }
      const c = v.confirm;
      const key = JSON.stringify([c && c.id, c && c.summary, c && c.detail, sa]);
      if (key !== cardKey) {
        cardKey = key;
        cSummary.scrollTop = cDetail.scrollTop = aList.scrollTop = 0;
        settleCards();
      }
      show(confirmCard, !!c);
      if (c) {
        const until = nowS() + c.seconds_left;
        if (c.id !== cState.id) cState = { id: c.id, total: Math.max(1, c.seconds_left), deadline: until };
        else if (until < cState.deadline - 1 || until > cState.deadline + 1) cState.deadline = until;
        setText(cSummary, c.summary);
        setText(cDetail, c.detail || '');
        show(cDetail, !!c.detail);
        drawConfirm();
      } else cState.id = null;
      show(sending, ready && !c);
      if (ready) setText(sendingText_, sendingText(v));
      const talk = (v.ui && v.ui.talk) || fmtShortcut(v.settings.talk_shortcut);
      const sig = talk;
      if (askKeys.dataset.k !== sig) {
        askKeys.dataset.k = sig;
        askKeys.replaceChildren(h('span', { class: 'keycap', title: 'Hold to talk' }, talk));
        hintKeys.replaceChildren(h('span', { class: 'keycap' }, talk));
      }
      mic.classList.toggle('on', !!v.listening);
      mic.setAttribute('aria-label', v.listening ? 'Listening' : 'Talk: hold ' + talk);
      ring.style.transform = 'scale(' + (1 + Math.min(1, v.mic_level || 0) * 0.35).toFixed(3) + ')';
      show(heard, !!v.transcript && (v.listening || v.buddy === 'thinking'));
      setText(heardText, v.transcript || '');

      const ns = [];
      const ui = v.ui || {};
      for (const n of v.notices || []) ns.push([n, 'Change']);
      if (ui.shortcut_error) ns.push([ui.shortcut_error, 'Change']);
      notices.replaceChildren(...ns.map(([t, l]) => h('div', { class: 'p-notice' }, icon('keyboard'), h('span', null, t),
        link(l, () => send({ type: 'open_settings' }), 'accent'))));

      live.classList.toggle('on', !!v.live_on);
      setText(liveText, v.live_on ? 'Listening and watching' : 'Talk while it watches and acts');
      const fake = providerOf(v.settings.provider).vendor === 'fake';
      setText(modeNote, fake && v.mode !== 'guide' ? 'The Demo model always runs as a dry run (or Guide): it plans and clicks nothing.'
        : (MODES.find((m) => m.v === v.mode) || { note: '' }).note);

      show(answer, !!v.answer);
      setText(answerText, v.answer || '');

      const waiting = !!v.task && (v.task.status === 'waiting' || v.buddy === 'waiting');
      trackSteps(v.task, waiting);
      show(now, !!v.task);
      if (v.task) { setText(nowTitle, v.task.title); nowTitle.title = v.task.title; drawSteps(); }

      const rs = (v.recent || []).slice(0, 3);
      const rsig = JSON.stringify(rs.map((r) => [r.id, r.title, r.status, r.seconds, Math.floor((nowS() - r.started_at) / 60)]));
      if (recentList.dataset.sig !== rsig) {
        recentList.dataset.sig = rsig;
        recentList.replaceChildren(...(rs.length ? rs.map((r) => h('div', { class: 'recent-row', title: r.title },
          glyph(statusGlyph(r.status)), h('span', { class: 't' }, r.title), h('span', { class: 'mono' }, duration(r.seconds)),
          h('span', { class: 'ago' }, ago(r.started_at)))) : [h('div', { class: 'empty' }, 'Nothing yet. Ask for something above.')]));
      }
    });
    setInterval(() => { if (V && V.task) drawSteps(); if (V && V.confirm) drawConfirm(); }, 250);

    // The window follows the content's natural height (the shell clamps it
    // to the screen; then only the activity scrolls).
    let lastH = 0;
    const report = () => {
      const hgt = Math.ceil(top.offsetHeight + actInner.offsetHeight + 1 + foot.offsetHeight);
      if (Math.abs(hgt - lastH) >= 1) { lastH = hgt; send({ type: 'ui_size', height: hgt }); }
    };
    const ro = new ResizeObserver(report);
    [top, actInner, foot].forEach((e) => ro.observe(e));
    // A hidden panel gets no resize callbacks; measure once now.
    setTimeout(report, 0);
    window.addEventListener('ff-shown', () => setTimeout(report, 0));

    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') { e.preventDefault(); send({ type: 'hide_panel' }); }
    });
    window.addEventListener('ff-shown', () => {
      panel.classList.remove('enter');
      void panel.offsetWidth;
      panel.classList.add('enter');
      activity.scrollTop = 0;
      input.focus();
      input.select();
    });
  }

  // ---------------------------------------------------------------- Settings

  function shortcutRecorder(which) {
    const key = which === 'talk' ? 'talk_shortcut' : 'open_shortcut';
    const other = which === 'talk' ? 'open_shortcut' : 'talk_shortcut';
    const caps = h('span');
    const msg = h('div', { class: 'msg' });
    let recording = false;
    let problem = null;
    const change = button('Change', 'small', () => (recording ? stop() : start()));
    const el = h('div', { class: 'recorder' }, h('div', { class: 'row' }, caps, change), msg);
    function paint() {
      el.classList.toggle('rec', recording);
      change.textContent = recording ? 'Cancel' : 'Change';
      const cur = S()[key];
      caps.replaceChildren(recording ? keycaps(['Press keys']) : keycaps(shortcutParts(cur)));
      const ui = (V && V.ui) || {};
      const m = problem || (which === 'talk' && ui.talk_note && !recording ? { t: ui.talk_note, c: 'warn' } : null);
      msg.className = 'msg' + (m ? ' ' + m.c : '');
      setText(msg, m ? m.t : '');
    }
    function onKey(e) {
      e.preventDefault();
      e.stopPropagation();
      const vk = e.keyCode;
      if (MODIFIER_VKS.includes(vk)) return;
      if (vk === 27 && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) { stop(); return; }
      const s = { ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey, win: e.metaKey, vk };
      const bare = !s.ctrl && !s.alt && !s.win;
      const fkey = vk >= 0x70 && vk <= 0x87;
      if (vk === 27) problem = { t: 'Esc stops Heffy. Pick another key.', c: 'bad' };
      else if (bare && !(fkey && (s.shift || vk >= 0x7C))) problem = { t: fmtShortcut(s) + ' is a key you type with. Add Ctrl, Alt or Win.', c: 'bad' };
      else if (sameShortcut(s, S()[other])) problem = { t: fmtShortcut(s) + ' is already a Heffy shortcut. Each one needs its own keys.', c: 'bad' };
      else { problem = null; save({ [key]: s }); }
      stop();
    }
    function start() {
      problem = null;
      recording = true;
      send({ type: 'ui_record', on: true });
      window.addEventListener('keydown', onKey, true);
      paint();
    }
    function stop() {
      if (recording) send({ type: 'ui_record', on: false });
      recording = false;
      window.removeEventListener('keydown', onKey, true);
      paint();
    }
    on(paint);
    return el;
  }

  function SettingsPage() {
    const TABS = [
      { id: 'general', t: 'General', icon: 'gear', color: '#6b7180' },
      { id: 'models', t: 'Models', icon: 'cpu', color: '#3f7be0' },
      { id: 'keys', t: 'API keys', icon: 'key', color: '#c98a12' },
      { id: 'voice', t: 'Voice', icon: 'mic', color: '#e2501f' },
      { id: 'shortcuts', t: 'Shortcuts', icon: 'command', color: '#6b7180' },
      { id: 'about', t: 'About', icon: 'info', color: '#6b7180' },
    ];
    let tab = 'general';
    const side = h('nav', { class: 'side', 'aria-label': 'Settings' }, h('div', { class: 'brand' }, drop(20), 'Settings'));
    const navs = {};
    for (const t of TABS) {
      navs[t.id] = h('button', { class: 'nav', type: 'button', role: 'tab', onclick: () => go(t.id) },
        h('span', { class: 'sq', style: { background: t.color } }, icon(t.icon)), t.t);
      side.append(navs[t.id]);
    }
    const title = h('div', { class: 'main-head', role: 'heading', 'aria-level': '1' });
    const body = h('div', { class: 'main-body' });
    const panes = {
      general: General(), models: Models(), keys: Keys(), voice: Voice(), shortcuts: Shortcuts(), about: About(),
    };
    body.append(...Object.values(panes));
    root.append(h('div', { class: 'win' }, side, h('main', { class: 'main' }, title, body)));
    // `voice` opens a tab; `voice:models` also scrolls to that part of it.
    function go(to) {
      const [id, anchor] = String(to).split(':');
      if (!panes[id]) return;
      tab = id;
      for (const t of TABS) {
        navs[t.id].setAttribute('aria-selected', String(t.id === id));
        show(panes[t.id], t.id === id);
      }
      setText(title, TABS.find((t) => t.id === id).t);
      body.scrollTop = 0;
      const at = anchor && panes[id].querySelector('[data-anchor="' + anchor + '"]');
      if (at) body.scrollTop = at.getBoundingClientRect().top - body.getBoundingClientRect().top - 6;
    }
    go(tab);
    window.addEventListener('ff-nav', (e) => go(e.detail));
  }

  function General() {
    const modeNote = h('div', { class: 'd' });
    on((v) => setText(modeNote, (MODES.find((m) => m.v === v.mode) || { note: '' }).note));
    const behaviour = group('Behaviour',
      h('div', { class: 'r stack' },
        h('div', { class: 'lbl' }, h('div', { class: 't' }, 'Mode'), modeNote),
        segments('Mode', MODES, () => V.mode, (m) => { send({ type: 'set_mode', mode: m }); }, (m) => m === 'drive' && !S().drive_consent)));

    const appSel = selectEl('App to share', () => {
      const apps = ((V && V.ui && V.ui.apps) || []).slice();
      const cur = S().private_app;
      if (cur && !apps.includes(cur)) apps.unshift(cur);
      return [['', 'Pick an app']].concat(apps.map((a) => [a, a]));
    }, () => S().private_app || '', (a) => save({ private_app: a || null }));
    const appRow = row('App to share', 'Only this app\u2019s windows are sent. Everything else is blacked out.',
      [appSel, link('Refresh', () => send({ type: 'ui_apps' }))]);
    on(() => show(appRow, S().capture_mode === 'private'));
    const sendLine = h('div', { class: 'r note' });
    on((v) => setText(sendLine, sendingText(Object.assign({}, v, { settings: S() })) + '.'));
    const share = group('What leaves your PC',
      row('Share', 'Whole screen sends every window on the display you use. Private mode sends one app.',
        segments('Share', [{ v: 'full', t: 'Whole screen' }, { v: 'private', t: 'Private: one app' }], () => S().capture_mode, (m) => save({ capture_mode: m }))),
      appRow,
      toggleRow('Let the model see Heffy', 'Off: the buddy, pills and panel are hidden from what the model sees.', 'see_freefall'),
      sendLine);

    const cd = h('span');
    on(() => setText(cd, Math.round(S().countdown) + ' s'));
    const step = (d) => save({ countdown: Math.min(10, Math.max(1, Math.round(S().countdown) + d)) });
    const safety = group('Safety',
      toggleRow('Ask before sending, deleting, paying or entering a password', 'Everything else runs without asking. Off: Heffy never asks.', 'confirm_risky'),
      row('Countdown', 'How long a confirmation waits. If you don\u2019t choose, Heffy does not do it.',
        h('div', { class: 'stepper' }, h('button', { type: 'button', 'aria-label': 'Shorter', onclick: () => step(-1) }, '\u2212'), cd,
          h('button', { type: 'button', 'aria-label': 'Longer', onclick: () => step(1) }, '+'))),
      toggleRow('Allow Drive mode', 'Drive uses your real mouse and keyboard. Press Esc twice to stop.', 'drive_consent'),
      row('Stop everything', 'Always on, in every app.', keycaps(['Esc', 'Esc'])));

    const buddy = group('Buddy',
      toggleRow('Show the buddy', 'The orange drop that shows what Heffy is doing.', 'show_buddy'),
      toggleRow('Follow my cursor when idle', null, 'follow_cursor', () => !S().show_buddy),
      toggleRow('Let Heffy draw on my screen', 'Boxes, arrows, numbered steps and written answers. Esc clears them.', 'drawing_on'));
    const startup = group('Startup and memory',
      toggleRow('Open Heffy when I sign in', null, 'launch_at_login'),
      toggleRow('Remember my recent tasks and preferences', 'Kept on this PC. A short summary goes to your model with each request.', 'memory_enabled'));
    const setup = group('Setup',
      row('Onboarding', 'Runs the first-run setup again. Your settings and consent stay.', button('Run onboarding again', '', () => send({ type: 'open_onboarding' }))));
    return h('div', null, behaviour, share, safety, buddy, startup, setup);
  }

  function Models() {
    const chips = h('div', { class: 'presets', role: 'radiogroup', 'aria-label': 'Provider' });
    const chipEls = PROVIDERS.map((p) => {
      const c = h('button', { class: 'chip', type: 'button', role: 'radio', onclick: () => save({ provider: p.v + ':' + p.model }) }, p.t);
      chips.append(c);
      return c;
    });
    const other = h('button', { class: 'chip', type: 'button', role: 'radio', onclick: () => { if (providerOf(S().provider).preset) save({ provider: 'openai-compatible:' }); } }, 'Other');
    chips.append(other);
    const modelField = textField('Model', () => {
      const p = providerOf(S().provider);
      return p.preset ? p.model : S().provider;
    }, (val) => {
      const p = providerOf(S().provider);
      save({ provider: p.preset ? p.preset.v + ':' + val : val });
    }, { class: 'field mono', style: { width: '100%' } });
    const modelLbl = h('div', { class: 'd' });
    const keyLine = h('div', { class: 'r note' });
    on(() => {
      const p = providerOf(S().provider);
      chipEls.forEach((c, i) => c.setAttribute('aria-checked', String(p.preset === PROVIDERS[i])));
      other.setAttribute('aria-checked', String(!p.preset));
      modelField.placeholder = p.preset ? p.preset.model : 'vendor:model';
      setText(modelLbl, p.preset ? 'Any ' + p.preset.t + ' model name. Sent as ' + S().provider : 'The whole spec, vendor:model. For example openai-compatible:my-model');
      keyLine.replaceChildren();
      if (p.preset && p.preset.key) {
        const k = (V.keys || []).find((x) => x.env === p.preset.key);
        keyLine.append(k && k.set ? h('span', { class: 'tag ok' }, icon('check'), 'Key saved') : h('span', { class: 'tag warn' }, 'No key yet'), ' ',
          h('span', null, ' Uses ', h('span', { class: 'mono' }, p.preset.key), '. '),
          link(k && k.set ? 'Manage keys' : 'Add the key', () => window.dispatchEvent(new CustomEvent('ff-nav', { detail: 'keys' })), 'accent'));
      } else if (p.preset) {
        keyLine.append('Runs on this PC with ' + p.preset.t + '. No key, nothing leaves the PC. ', link('Get ' + p.preset.t, () => openUrl(p.preset.url), 'accent'));
      } else {
        keyLine.append('A custom provider uses the keys and settings of the brain you run.');
      }
    });
    const planner = group('Planner',
      h('div', { class: 'r stack' }, h('div', { class: 'lbl' }, h('div', { class: 't' }, 'Provider'), h('div', { class: 'd' }, 'The model that plans every step. Changing it restarts the brain.')), chips),
      h('div', { class: 'r stack' }, h('div', { class: 'lbl' }, h('div', { class: 't' }, 'Model'), modelLbl), modelField),
      keyLine);

    const deciderSel = selectEl('Decider', () => {
      const opts = [['local', 'On this PC (no key)'], ['openai:gpt-6-luna', 'OpenAI gpt-6-luna'], ['structured:' + S().provider, 'The planner model']];
      if (!opts.some((o) => o[0] === S().decider)) opts.push([S().decider, S().decider]);
      return opts;
    }, () => S().decider, (d) => save({ decider: d }));
    const liveSel = selectEl('Live model', () => {
      const opts = LIVE.slice();
      if (!opts.some((o) => o[0] === S().live_provider)) opts.push([S().live_provider, S().live_provider]);
      return opts;
    }, () => S().live_provider, (d) => save({ live_provider: d }));
    const checks = group('Checks and Live',
      row('Safety decider', 'Decides whether a step is risky and must ask you first.', deciderSel),
      row('Live model', 'Streams your voice and screen while Live is on.', liveSel));

    const bDot = h('span', { class: 'dot' });
    const bText = h('span', { class: 'callout' });
    const bRetry = button('Retry', 'small', () => send({ type: 'retry_brain' }));
    const bDetail = h('div', { class: 'r note sel' });
    on((v) => {
      const st = v.brain.state;
      const unverified = st === 'ready' && !!v.brain_unverified;
      setText(bText, unverified ? 'Connected, not verified' : { ready: 'Connected', starting: 'Starting', foreign: 'Another program holds the port', failed: 'Not running', stopped: 'Stopped' }[st] || st);
      bDot.style.background = unverified ? 'var(--hold)' : st === 'ready' ? 'var(--landed)' : st === 'starting' ? 'var(--hold)' : 'var(--cutaway)';
      show(bRetry, st === 'failed' || st === 'foreign' || st === 'stopped');
      show(bDetail, !!v.brain.detail);
      setText(bDetail, v.brain.detail || '');
    });
    const brain = group('Brain',
      row('Status', null, [bDot, bText, bRetry]),
      bDetail,
      row('Brain URL', 'Where the app talks to its brain. Local by default.', textField('Brain URL', () => S().brain_url, (u) => save({ brain_url: u }), { class: 'field mono', style: { width: '300px' } })),
      toggleRow('Start the brain automatically', 'When nothing answers at a local URL, Heffy starts one with your model and keys.', 'auto_start_brain'));
    return h('div', null, planner, checks, brain);
  }

  function Keys() {
    const replacing = {};
    const rowsBox = h('div', { class: 'rows' });
    const made = {};
    function keyRow(env) {
      const p = PROVIDERS.find((x) => x.key === env);
      const input = h('input', { class: 'field mono', type: 'password', placeholder: 'Paste the key', autocomplete: 'off', spellcheck: 'false', 'aria-label': (KEY_NAMES[env] || env) + ' key', style: { width: '220px' } });
      const saveKey = () => {
        const value = input.value.trim();
        if (!value) return;
        send({ type: 'save_key', env, value });
        input.value = '';
        replacing[env] = false;
        saveBtn.disabled = true;
        render();
      };
      const saveBtn = button('Save', 'small primary', saveKey);
      saveBtn.disabled = true;
      input.addEventListener('input', () => { saveBtn.disabled = !input.value.trim(); });
      input.addEventListener('keydown', (e) => { if (e.key === 'Enter' && !saveBtn.disabled) saveKey(); if (e.key === 'Escape' && replacing[env]) { replacing[env] = false; input.value = ''; render(); } });
      const savedTag = h('span', { class: 'tag ok' }, icon('check'), 'Saved');
      const replaceBtn = button('Replace', 'small', () => { replacing[env] = true; render(); input.focus(); });
      const removeBtn = button('Remove', 'small danger', () => send({ type: 'delete_key', env }));
      const cancel = link('Cancel', () => { replacing[env] = false; input.value = ''; render(); });
      const ctl = h('div', { class: 'ctl' });
      const desc = h('div', { class: 'd' }, h('div', { class: 'mono' }, env));
      if (p) desc.append(h('div', { style: { 'margin-top': '3px' } }, link('Get a key at ' + p.host, () => openUrl(p.url), 'accent')));
      const el = h('div', { class: 'r' }, h('div', { class: 'lbl' }, h('div', { class: 't' }, KEY_NAMES[env] || env), desc), ctl);
      return {
        el,
        update(k) {
          const editing = !k.set || replacing[env];
          const want = editing ? [input, saveBtn].concat(k.set ? [cancel] : []) : [savedTag, replaceBtn, removeBtn];
          if (want.some((w, i) => ctl.children[i] !== w) || ctl.children.length !== want.length) ctl.replaceChildren(...want);
        },
      };
    }
    on((v) => {
      for (const k of v.keys || []) {
        if (!made[k.env]) { made[k.env] = keyRow(k.env); rowsBox.append(made[k.env].el); }
        made[k.env].update(k);
      }
    });
    const note = h('div', { class: 'rows' }, h('div', { class: 'r note' },
      'Keys are kept in Windows Credential Manager. Heffy never shows a saved key again, and hands the selected model\u2019s key (and the OpenAI key, for voice) only to the brain it starts on this PC, as that process\u2019s environment: never over the network, never to files or logs. Saving a key restarts that brain.'));
    return h('div', null, h('div', { class: 'group' }, h('h3', null, 'API keys'), rowsBox), h('div', { class: 'group' }, note));
  }

  // ---------------------------------------------------------------- speech to text

  // Speech to text, in three groups (TASK-VOICE 2): a model on this PC, a
  // service with an API key, or your own server. The cloud lines say what
  // trying costs only where the service's own page states it; every one
  // links to that page.
  const STT_SERVICES = [
    { v: 'groq', t: 'Groq', model: 'whisper-large-v3-turbo', key: 'GROQ_API_KEY', trial: 'Free plan with usage limits', price: 'https://groq.com/pricing', keyUrl: 'https://console.groq.com/keys', keyHost: 'console.groq.com' },
    { v: 'assemblyai', t: 'AssemblyAI', model: 'assemblyai-stt-3-7', key: 'ASSEMBLYAI_API_KEY', trial: '$50 free credit when you sign up, no card needed', price: 'https://www.assemblyai.com/pricing', keyUrl: 'https://www.assemblyai.com/dashboard/api-keys', keyHost: 'assemblyai.com' },
    { v: 'deepgram', t: 'Deepgram', model: 'nova-3', key: 'DEEPGRAM_API_KEY', trial: '$200 free credit when you sign up, no card needed', price: 'https://deepgram.com/pricing', keyUrl: 'https://console.deepgram.com/', keyHost: 'console.deepgram.com' },
    { v: 'gemini', t: 'Gemini', model: 'gemini-3.5-flash-lite', key: 'GEMINI_API_KEY', trial: 'Free tier with usage limits', price: 'https://ai.google.dev/gemini-api/docs/pricing', keyUrl: 'https://aistudio.google.com/apikey', keyHost: 'aistudio.google.com' },
    { v: 'openai', t: 'OpenAI', model: 'gpt-4o-mini-transcribe', key: 'OPENAI_API_KEY', trial: 'Pay as you go', price: 'https://developers.openai.com/api/docs/pricing', keyUrl: 'https://platform.openai.com/api-keys', keyHost: 'platform.openai.com' },
  ];
  const CUSTOM_STT = 'custom-stt';
  const sttVendor = (spec) => String(spec || '').split(':')[0];
  const sttModel = (spec) => { const s = String(spec || ''); const i = s.indexOf(':'); return i < 0 ? '' : s.slice(i + 1); };
  const keySaved = (env) => !!((V && V.keys) || []).find((k) => k.env === env && k.set);
  const bestFor = (lang) => ((V && V.speech_models) || []).find((m) => (m.best_for || []).includes(lang)) || null;
  // Can Heffy turn speech into text with what is chosen now? Why not, if not.
  function sttProblem(s) {
    if (s.voice_local) {
      const m = ((V && V.speech_models) || []).find((x) => x.spec === s.speech_model);
      if (!m || !m.installed) return 'Download a speech model or pick a service first';
      return null;
    }
    const v = sttVendor(s.stt);
    if (v === CUSTOM_STT) return String(s.stt_base_url || '').trim() ? null : 'Type your server’s address first';
    const svc = STT_SERVICES.find((x) => x.v === v);
    if (svc && !keySaved(svc.key)) return 'Save the ' + svc.t + ' key first';
    if (!svc && !String(s.stt || '').trim()) return 'Pick how Heffy turns speech into text';
    return null;
  }
  // The last key check, when it is about `spec` (and `url` for your server).
  function checkOf(spec, url) {
    const c = V && V.stt_check;
    return c && c.spec === spec && (sttVendor(spec) !== CUSTOM_STT || c.base_url === (url || '')) ? c : null;
  }
  function checkLine(el, c) {
    if (!c) { el.replaceChildren(); show(el, false); return; }
    show(el, true);
    el.className = 'stt-check' + (c.running ? '' : c.ok ? ' ok' : ' bad');
    el.replaceChildren(c.running ? h('span', { class: 'spinner' }) : icon(c.ok ? 'check' : 'warn'), h('span', { class: 'sel' }, c.running ? 'Checking…' : c.message));
  }
  // A key field for `env`: paste and save, or saved with Replace and Remove.
  function keyEditor(env, name) {
    let replacing = false;
    const input = h('input', { class: 'field mono', type: 'password', placeholder: 'Paste the ' + name + ' key', autocomplete: 'off', spellcheck: 'false', 'aria-label': name + ' key' });
    const saveBtn = button('Save key', 'small primary', () => {
      const value = input.value.trim();
      if (!value) return;
      send({ type: 'save_key', env, value });
      input.value = '';
      replacing = false;
      saveBtn.disabled = true;
      render();
    });
    saveBtn.disabled = true;
    input.addEventListener('input', () => { saveBtn.disabled = !input.value.trim(); });
    input.addEventListener('keydown', (e) => { if (e.key === 'Enter' && !saveBtn.disabled) saveBtn.click(); });
    const saved = h('span', { class: 'tag ok' }, icon('check'), 'Key saved');
    const replace = button('Replace', 'small', () => { replacing = true; render(); input.focus(); });
    const remove = button('Remove', 'small danger', () => send({ type: 'delete_key', env }));
    const el = h('div', { class: 'stt-key row' });
    on(() => {
      const want = keySaved(env) && !replacing ? [saved, replace, remove] : [input, saveBtn];
      if (want.some((w, i) => el.children[i] !== w) || el.children.length !== want.length) el.replaceChildren(...want);
    });
    return el;
  }

  // The three groups. `ob`: the onboarding's look (bigger cards).
  function SttPicker(ob) {
    const wrap = h('div', { class: 'stt' + (ob ? ' ob' : '') });
    const head = (title, desc) => h('div', { class: 'stt-head' }, h('span', { class: 't' }, title), desc ? h('span', { class: 'd' }, desc) : null);

    // Russian (or another language a model is best at): suggest that model.
    const suggest = h('div', { class: 'stt-suggest' });
    on((v) => {
      const s = S();
      const m = bestFor(s.voice_language);
      const using = m && s.voice_local && s.speech_model === m.spec;
      const sig = JSON.stringify([m && [m.spec, m.installed, m.progress != null], using, s.voice_language]);
      if (suggest.dataset.sig === sig) return;
      suggest.dataset.sig = sig;
      show(suggest, !!m && !using);
      if (!m || using) return;
      const lang = (LANGUAGES.find((l) => l[0] === s.voice_language) || [0, s.voice_language])[1];
      const act = m.installed ? button('Use ' + m.name, 'small primary', () => save({ voice_local: true, speech_model: m.spec }))
        : m.progress != null ? h('span', { class: 'caption' }, 'Downloading…')
          : button([icon('download'), 'Download ' + m.name + ' (' + sizeText(m.size_mb) + ')'], 'small primary', () => send({ type: 'install_speech_model', spec: m.spec }), { disabled: modelsBusy(v) || !!v.speech_problem });
      suggest.replaceChildren(icon('info'), h('span', { class: 'grow' }, 'For ' + lang + ', ' + m.name + ' is the most accurate model on this PC, and your voice stays here.'), act);
    });

    // On this PC.
    const local = h('div', { class: 'rows' });
    on((v) => {
      const s = S();
      const sig = JSON.stringify([v.speech_models, v.speech_problem, s.speech_model, s.voice_local, s.voice_language]);
      if (local.dataset.sig === sig) return;
      local.dataset.sig = sig;
      const busy = modelsBusy(v);
      const rows = (v.speech_models || []).map((m) => {
        const chosen = s.voice_local && s.speech_model === m.spec;
        const pick = () => { if (m.installed && !m.removing) save({ voice_local: true, speech_model: m.spec }); };
        const radio = h('button', { class: 'radio', type: 'button', role: 'radio', 'aria-checked': String(chosen), 'aria-label': 'Use ' + m.name, disabled: !m.installed || m.removing, onclick: pick });
        let right;
        if (m.checking) right = [h('span', { class: 'spinner', title: 'Checking' })];
        else if (m.progress != null) {
          const pct = Math.round(m.progress * 100);
          right = [h('div', { class: 'progress', role: 'progressbar', 'aria-valuenow': String(pct), 'aria-valuemin': '0', 'aria-valuemax': '100' }, h('i', { style: { width: pct + '%' } })),
            h('span', { class: 'pct' }, pct + '%'), button('Cancel', 'small', () => send({ type: 'cancel_speech_model' }))];
        } else if (m.removing) right = [h('span', { class: 'spinner' }), h('span', { class: 'caption' }, 'Removing')];
        else if (m.installed) {
          right = [chosen ? h('span', { class: 'tag ok' }, icon('check'), 'In use') : h('span', { class: 'tag' }, 'On this PC')];
          if (!ob) right.push(button('Remove', 'small', () => send({ type: 'remove_speech_model', spec: m.spec }), { disabled: busy }));
        } else right = [button([icon('download'), 'Download'], 'small', () => send({ type: 'install_speech_model', spec: m.spec }), { disabled: busy || !!v.speech_problem })];
        const best = (m.best_for || []).length ? h('span', { class: 'tag best' }, 'Best for ' + (m.best_for || []).map((c) => (LANGUAGES.find((l) => l[0] === c) || [0, c])[1]).join(', ')) : null;
        const facts = [m.languages, m.speed].filter(Boolean).join(' · ');
        return h('div', { class: 'model-row' + (m.error ? ' has-err' : '') + (chosen ? ' on' : ''), onclick: (e) => { if (!e.target.closest('button')) pick(); } }, radio,
          h('div', { class: 'grow' }, h('div', { class: 'nm' }, m.name, h('span', { class: 'mb' }, sizeText(m.size_mb)), best),
            h('div', { class: 'sz' }, facts), h('div', { class: 'sz' }, m.note),
            m.error ? h('div', { class: 'err sel' }, m.error) : null),
          h('div', { class: 'ctl row' }, right));
      });
      if (v.speech_problem) rows.unshift(h('div', { class: 'r note' }, v.speech_problem));
      local.replaceChildren(...rows);
    });

    // With an API key.
    const cloud = h('div', { class: 'rows' });
    for (const svc of STT_SERVICES) {
      const spec = () => (sttVendor(S().stt) === svc.v && sttModel(S().stt) ? S().stt : svc.v + ':' + svc.model);
      const chosen = () => !S().voice_local && sttVendor(S().stt) === svc.v;
      const pick = () => { if (!chosen()) save({ voice_local: false, stt: svc.v + ':' + svc.model }); };
      const radio = h('button', { class: 'radio', type: 'button', role: 'radio', 'aria-label': 'Use ' + svc.t, onclick: pick });
      const tag = h('span');
      const checkBtn = button('Check the key', 'small', () => send({ type: 'check_stt', spec: spec(), base_url: '' }));
      const result = h('div', { class: 'stt-check' });
      const more = h('div', { class: 'stt-more' }, keyEditor(svc.key, svc.t),
        h('div', { class: 'row', style: { gap: '10px', 'flex-wrap': 'wrap' } }, checkBtn, result),
        h('div', { class: 'faint', style: { 'font-size': '12px' } }, 'No key yet? ', link('Get one at ' + svc.keyHost, () => openUrl(svc.keyUrl), 'accent'),
          '. It is kept in Windows Credential Manager and goes only to the brain on this PC.'));
      const row = h('div', { class: 'model-row stt-svc', onclick: (e) => { if (!e.target.closest('button, input, a')) pick(); } }, radio,
        h('div', { class: 'grow' }, h('div', { class: 'nm' }, svc.t, h('span', { class: 'mb' }, svc.model)),
          h('div', { class: 'sz' }, svc.trial, ' · ', link('Prices', () => openUrl(svc.price), 'accent')), more),
        h('div', { class: 'ctl row' }, tag));
      on(() => {
        const on_ = chosen();
        radio.setAttribute('aria-checked', String(on_));
        row.classList.toggle('on', on_);
        show(more, on_);
        const has = keySaved(svc.key);
        const want = has ? 'ok' : 'none';
        if (tag.dataset.k !== want) { tag.dataset.k = want; tag.replaceChildren(has ? h('span', { class: 'tag ok' }, icon('check'), 'Key saved') : h('span', { class: 'tag' }, 'No key')); }
        show(checkBtn, has);
        checkBtn.disabled = !!(checkOf(spec()) && checkOf(spec()).running);
        checkLine(result, has ? checkOf(spec()) : null);
      });
      cloud.append(row);
    }

    // Your own server.
    const custom = h('div', { class: 'rows' });
    {
      const chosen = () => !S().voice_local && sttVendor(S().stt) === CUSTOM_STT;
      const pick = () => { if (!chosen()) save({ voice_local: false, stt: CUSTOM_STT + ':' + (sttModel(S().stt) && sttVendor(S().stt) === CUSTOM_STT ? sttModel(S().stt) : 'whisper-1') }); };
      const radio = h('button', { class: 'radio', type: 'button', role: 'radio', 'aria-label': 'Use your own server', onclick: pick });
      const url = textField('Server address', () => S().stt_base_url, (x) => save({ stt_base_url: x }), { class: 'field mono', placeholder: 'For example https://speech.example.com/v1' });
      const model = textField('Model', () => sttModel(S().stt), (x) => save({ stt: CUSTOM_STT + ':' + (x || 'whisper-1') }), { class: 'field mono', placeholder: 'whisper-1' });
      const urlErr = h('div', { class: 'err' });
      on(() => {
        const u = String(S().stt_base_url || '').trim();
        const bad = u && !/^https:\/\/[^/@\s]+/i.test(u) && !/^http:\/\/(127\.0\.0\.1|localhost|\[::1\])(:\d+)?(\/|$)/i.test(u);
        setText(urlErr, bad ? 'Use https://, or plain http:// only for a server on this PC.' : '');
        show(urlErr, !!bad);
      });
      const checkBtn = button('Check the server', 'small', () => send({ type: 'check_stt', spec: S().stt, base_url: S().stt_base_url || '' }));
      const result = h('div', { class: 'stt-check' });
      const more = h('div', { class: 'stt-more' },
        h('div', { class: 'stt-fields' }, h('label', null, h('span', null, 'Address'), url), h('label', null, h('span', null, 'Model'), model)), urlErr,
        h('div', { class: 'faint', style: { 'font-size': '12px' } }, 'Key, if your server needs one:'), keyEditor('CUSTOM_STT_API_KEY', 'server'),
        h('div', { class: 'row', style: { gap: '10px', 'flex-wrap': 'wrap' } }, checkBtn, result));
      const row = h('div', { class: 'model-row stt-svc', onclick: (e) => { if (!e.target.closest('button, input, a, label')) pick(); } }, radio,
        h('div', { class: 'grow' }, h('div', { class: 'nm' }, 'Your own server'),
          h('div', { class: 'sz' }, 'Any OpenAI-compatible speech server, like a Whisper server on your network. Your voice goes only there.'), more));
      on(() => {
        const on_ = chosen();
        radio.setAttribute('aria-checked', String(on_));
        row.classList.toggle('on', on_);
        show(more, on_);
        const c = checkOf(S().stt, String(S().stt_base_url || '').trim());
        checkBtn.disabled = !String(S().stt_base_url || '').trim() || !!(c && c.running);
        checkLine(result, c);
      });
      custom.append(row);
    }

    // What is chosen now, and whether it works: the first thing to read.
    const now = h('div', { class: 'stt-now' });
    on((v) => {
      const s = S();
      const problem = sttProblem(s);
      let what;
      if (s.voice_local) {
        const m = (v.speech_models || []).find((x) => x.spec === s.speech_model);
        what = (m ? m.name : (s.speech_model || 'a speech model')) + ' on this PC';
      } else if (sttVendor(s.stt) === CUSTOM_STT) what = 'your own server';
      else {
        const svc = STT_SERVICES.find((x) => x.v === sttVendor(s.stt));
        what = svc ? svc.t : (s.stt || 'nothing yet');
      }
      const sig = JSON.stringify([what, problem]);
      if (now.dataset.sig === sig) return;
      now.dataset.sig = sig;
      now.className = 'stt-now' + (problem ? ' warn' : ' ok');
      let text = 'Now: ' + what + '.';
      if (problem && s.voice_local) text = 'Nothing is set up yet. Download a model below, or pick a service.';
      else if (problem && sttVendor(s.stt) === CUSTOM_STT) text = 'Now: your own server, but it has no address yet. Type it below.';
      else if (problem) text = 'Now: ' + what + ', but no key is saved. Save the key below, or pick another choice.';
      now.replaceChildren(icon(problem ? 'warn' : 'check'), h('span', null, text));
    });
    wrap.append(now, suggest,
      head('On this PC', 'Your voice never leaves the computer. Needs a download and a reasonably fast PC.'), local,
      head('With an API key', 'For a slow or older PC: the service does the work. Your voice goes to the company you pick, only while you talk.'), cloud,
      head('Your own server', null), custom);
    return wrap;
  }

  // The language you speak: helps speech to text and suggests the best model for it.
  function languageSelect() {
    return selectEl('Language', () => LANGUAGES, () => S().voice_language || 'auto', (x) => save({ voice_language: x }));
  }

  function Voice() {
    const micSel = selectEl('Microphone', () => [['', 'System default']].concat((V.microphones || []).map(([id, name]) => [id, name])),
      () => S().microphone_id || '', (id) => save({ microphone_id: id || null }), '');
    micSel.style.width = '260px';
    const access = h('div', { class: 'ctl' });
    const accessRow = h('div', { class: 'r' }, h('div', { class: 'lbl' }, h('div', { class: 't' }, 'Microphone access'),
      h('div', { class: 'd' }, 'Windows asks once for desktop apps: Settings > Privacy & security > Microphone.')), access);
    on((v) => {
      const a = (v.ui && v.ui.mic_access) || 'unknown';
      show(accessRow, a !== 'unknown');
      access.replaceChildren(a === 'denied' ? h('span', { class: 'tag bad' }, 'Blocked') : h('span', { class: 'tag ok' }, icon('check'), 'Allowed'),
        a === 'denied' ? button('Open Settings', 'small', () => openUrl('ms-settings:privacy-microphone')) : '');
    });
    const mic = group('Microphone',
      row('Microphone', 'Opens while you hold the talk keys, and stays open while Live or listening for the name is on.', micSel),
      accessRow,
      row('Format', null, h('span', { class: 'mono faint' }, '24 kHz mono, 40 ms chunks')));

    // Wake word: on/off, the name, how eagerly it answers, the sound, the model.
    const nameInput = h('input', { class: 'field', type: 'text', spellcheck: 'false', maxlength: '41', 'aria-label': 'Name', style: { width: '160px' } });
    const nameErr = h('div', { class: 'err', role: 'alert' });
    const nameDesc = h('div', { class: 'd' });
    const commitName = () => {
      const c = checkWakeWord(nameInput.value);
      setText(nameErr, c.err || '');
      show(nameErr, !!c.err);
      if (!c.err && c.w !== S().wake_word) save({ wake_word: c.w });
    };
    nameInput.addEventListener('change', commitName);
    nameInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') nameInput.blur(); });
    show(nameErr, false);
    on((v) => {
      if (document.activeElement !== nameInput && !nameErr.textContent) nameInput.value = S().wake_word || 'Heffy';
      const w = v.wake || {};
      setText(nameDesc, w.listening && (w.heard_as || []).length
        ? 'Heard as ' + w.heard_as.join(' \u00B7 ') + '. Say it at the start of a request.'
        : '3 to 20 letters, Latin or Cyrillic. A rare name with clear sounds works best; everyday words are refused.');
    });
    const nameRow = h('div', { class: 'r' }, h('div', { class: 'lbl' }, h('div', { class: 't' }, 'Name'), nameDesc, nameErr), h('div', { class: 'ctl' }, nameInput));
    const SENS = [
      { v: 'low', t: 'Low', note: 'Answers only a clear name. Fewer false starts.' },
      { v: 'normal', t: 'Normal' },
      { v: 'high', t: 'High', note: 'Answers a quiet or quick name. More false starts.' },
    ];
    const wakeOff = () => !S().wake_on;
    const sensRow = row('Sensitivity', 'Raise it if Heffy misses its name, lower it if it starts by itself.',
      segments('Sensitivity', SENS, () => S().wake_sensitivity || 'normal', (x) => save({ wake_sensitivity: x })));
    const chimeRow = toggleRow('Sound when it hears the name', 'A short soft sound, then say your request.', 'wake_chime', wakeOff);
    const wakeModelRow = h('div', { class: 'rows' });
    const wakeState = h('div', { class: 'r note sel' });
    on((v) => {
      const w = v.wake || {};
      const m = wakeModel(v);
      const sig = JSON.stringify([m, S().wake_on, modelsBusy(v)]);
      if (wakeModelRow.dataset.sig !== sig) {
        wakeModelRow.dataset.sig = sig;
        let right;
        if (m.checking) right = [h('span', { class: 'spinner', title: 'Checking' })];
        else if (m.progress != null) {
          const pct = Math.round(m.progress * 100);
          right = [h('div', { class: 'progress', role: 'progressbar', 'aria-valuenow': String(pct), 'aria-valuemin': '0', 'aria-valuemax': '100' }, h('i', { style: { width: pct + '%' } })),
            h('span', { class: 'pct' }, pct + '%'), button('Cancel', 'small', () => send({ type: 'cancel_speech_model' }))];
        } else if (m.removing) right = [h('span', { class: 'spinner' }), h('span', { class: 'caption' }, 'Removing')];
        else if (m.installed) right = [h('span', { class: 'tag' }, 'On this PC'),
          button('Remove', 'small', () => send({ type: 'remove_speech_model', spec: 'wake' }), { disabled: modelsBusy(v) })];
        else right = [button([icon('download'), 'Download'], 'small', () => send({ type: 'install_speech_model', spec: 'wake' }), { disabled: modelsBusy(v) })];
        const size = sizeText(m.size_mb);
        wakeModelRow.replaceChildren(h('div', { class: 'model-row' + (m.error ? ' has-err' : '') },
          h('div', { class: 'grow' }, h('div', { class: 'nm' }, 'Name detector', size ? h('span', { class: 'mb' }, size) : null),
            h('div', { class: 'sz' }, 'Two small models, English and Russian. Downloaded once, then it works offline.'),
            m.error ? h('div', { class: 'err sel' }, m.error) : null),
          h('div', { class: 'ctl row' }, right)));
      }
      let state = '';
      if (w.error) state = w.error;
      else if (w.heard) state = 'Heard the name. Listening to your request.';
      else if (w.paused) state = 'Paused while Windows is locked or shows a secure screen. The microphone is closed until you are back.';
      else if (w.listening) state = 'Listening for \u201C' + (S().wake_word || 'Heffy') + '\u201D. It pauses while you hold the talk keys, while Live is on, while Heffy speaks and while Windows is locked.';
      else if (S().wake_on && !w.armed) state = 'Starts when you finish setting up Heffy.';
      else if (S().wake_on && m.progress != null) state = 'Downloading the name detector. Listening starts when it is done.';
      else if (S().wake_on && v.brain.state !== 'ready') state = 'Listening starts when the brain is connected.';
      setText(wakeState, state);
      show(wakeState, !!state);
      wakeState.style.color = w.error ? '#ff8aa0' : '';
      [nameRow, sensRow].forEach((r) => r.classList.toggle('disabled', wakeOff()));
    });
    const wakeAudioBox = h('div');
    on((v) => {
      const sig = JSON.stringify([v.wake && v.wake.audio_to, v.wake && v.wake.local_offer]);
      if (wakeAudioBox.dataset.k === sig) return;
      wakeAudioBox.dataset.k = sig;
      const el = wakeAudio(v);
      wakeAudioBox.replaceChildren(...(el ? [el] : []));
    });
    const wakeGroup = group('Wake word',
      toggleRow('Listen for the name', WAKE_LINE, 'wake_on'),
      wakeAudioBox,
      wakeState,
      nameRow,
      sensRow,
      chimeRow);
    wakeGroup.append(h('div', { style: { height: '10px' } }), wakeModelRow);
    wakeGroup.dataset.anchor = 'wake';

    const stt = h('div', { 'data-anchor': 'models' },
      group('Speech to text', row('Language', 'The language you speak. Helps speech to text and the model.', languageSelect())),
      SttPicker(false));

    const off = () => !S().voice_on;
    // OpenAI voices need the cloud voice of the macOS app, which this build
    // does not have yet: Windows speaks, whatever an older setting says.
    const voiceSel = selectEl('Voice', () => [['', 'Default']].concat(((V.ui && V.ui.voices) || []).map((x) => [x, x])),
      () => S().voice_name || '', (x) => save({ voice_name: x || null }));
    const rate = h('input', { type: 'range', min: '0.5', max: '2', step: '0.1', 'aria-label': 'Speech rate', onchange: () => save({ voice_rate: parseFloat(rate.value) }) });
    on(() => { if (document.activeElement !== rate) rate.value = String(S().voice_rate || 1); rate.disabled = off(); voiceSel.disabled = off(); });
    const engineNote = h('div', { class: 'r note' }, 'Spoken by Windows on this PC: no key, nothing leaves your computer. The talk keys or Esc stop it at once.');
    const NO_CLOUD_VOICE = 'OpenAI voices are not in the Windows app yet, so Windows speaks the replies.';
    const spoken = group('Spoken replies',
      toggleRow('Speak replies', 'Off by default. Answers are always written on screen; this reads them out loud too.', 'voice_on'),
      row('Voice engine', NO_CLOUD_VOICE, segments('Voice engine', [{ v: 'system', t: 'On this PC' }, { v: 'openai', t: 'OpenAI (cloud)', off: NO_CLOUD_VOICE }],
        () => 'system', (x) => save({ voice_engine: x, voice_name: null }), (x) => x === 'openai')),
      row('Voice', null, voiceSel),
      row('Rate', null, [h('span', { class: 'caption' }, 'Slow'), rate, h('span', { class: 'caption' }, 'Fast')]),
      engineNote);
    spoken.dataset.anchor = 'spoken';
    return h('div', null, mic, wakeGroup, stt, spoken);
  }

  function Shortcuts() {
    const err = h('div', { class: 'r note' });
    on((v) => {
      const e = v.ui && v.ui.shortcut_error;
      show(err, !!e);
      err.style.color = '#ff8aa0';
      setText(err, e || '');
    });
    const restore = link('Restore Ctrl+Space', () => save({ talk_shortcut: { ctrl: true, shift: false, alt: false, win: false, vk: 0x20 } }), 'accent');
    on(() => show(restore, !sameShortcut(S().talk_shortcut, { ctrl: true, vk: 0x20 })));
    return h('div', null,
      group('Keys',
        row('Talk (hold)', 'Hold to talk from any app. Let go and Heffy acts.', shortcutRecorder('talk')),
        row('Open Heffy', 'Opens this panel from any app, even when the tray icon is hidden.', shortcutRecorder('open')),
        row('Stop everything', 'Always on and cannot be changed.', keycaps(['Esc', 'Esc'])),
        err),
      h('div', { class: 'group' }, h('div', { class: 'rows' }, h('div', { class: 'r note' },
        'Shortcuts Windows already uses (Alt+Tab, Win+L, Ctrl+C and others) are refused. A shortcut another program holds is named here. ', restore))));
  }

  function About() {
    const ver = h('div', { class: 'callout' });
    on((v) => setText(ver, 'Version ' + (v.version || '') + '. Open source, model-agnostic.'));
    return h('div', null,
      h('div', { class: 'group' }, h('div', { class: 'rows' }, h('div', { class: 'about-hero' }, drop(48), h('div', null, h('div', { class: 'nm' }, 'Heffy'), ver,
        link('Built on Freefall by Walid Boulanouar (MIT)', () => openUrl('https://github.com/walidboulanouar/freefall'), 'accent credit'))))),
      group('Updates',
        h('div', { class: 'r note' }, 'Heffy does not check for updates by itself yet. New versions, with their SHA256SUMS, are on the releases page.'),
        row('Releases', null, button('Open on GitHub', '', () => openUrl('https://github.com/arcticloud/freefall/releases'))),
        row('Source code', 'MIT licence.', button('github.com/arcticloud/freefall', '', () => openUrl('https://github.com/arcticloud/freefall')))));
  }

  // ---------------------------------------------------------------- History

  function HistoryPage() {
    let selected = null;
    let query = '';
    const search = h('input', { class: 'field', type: 'search', placeholder: 'Search tasks', 'aria-label': 'Search tasks', spellcheck: 'false' });
    search.addEventListener('input', () => { query = search.value.trim().toLowerCase(); render(); });
    const list = h('div', { class: 'hist-list', role: 'listbox', 'aria-label': 'Tasks' });
    const side = h('div', { class: 'hist-side' }, h('div', { class: 'brand row', style: { padding: '14px 18px 2px', 'font-weight': '600', 'font-size': '14px', gap: '9px' } }, drop(20), 'History'),
      h('div', { class: 'hist-search' }, h('div', { class: 'search' }, icon('search'), search)), list);
    const detail = h('div', { class: 'main' });
    root.append(h('div', { class: 'win' }, side, detail));
    const filtered = () => (V.recent || []).filter((t) => !query || t.title.toLowerCase().includes(query));
    on(() => {
      const items = filtered();
      if (!items.some((t) => t.id === selected)) selected = items.length ? items[0].id : null;
      const groups = [];
      for (const t of items) {
        const d = dayOf(t.started_at);
        const g = d === 'Today' || d === 'Yesterday' ? d : 'Earlier';
        let gg = groups.find((x) => x.name === g);
        if (!gg) groups.push(gg = { name: g, items: [] });
        gg.items.push(t);
      }
      list.replaceChildren(...(items.length ? groups.flatMap((g) => [h('h4', null, g.name)].concat(g.items.map((t) =>
        h('button', { class: 'hrow', type: 'button', role: 'option', 'aria-selected': String(t.id === selected), onclick: () => { selected = t.id; render(); } },
          glyph(statusGlyph(t.status)),
          h('div', { class: 'tt' }, h('div', { class: 't' }, t.title), h('div', { class: 's' }, clock(t.started_at) + ' \u00B7 ' + modeTitle(t.mode) + (t.origin === 'wake' ? ' \u00B7 Heard by voice' : ''))),
          h('span', { class: 'mono' }, duration(t.seconds)))))) : [h('div', { class: 'empty', style: { padding: '12px 10px' } }, query ? 'No tasks match your search' : 'No tasks yet')]));
      const t = items.find((x) => x.id === selected);
      if (!t) {
        detail.replaceChildren(h('div', { class: 'blank' }, icon('clock'), query ? 'No tasks match your search' : 'No tasks yet. Ask Heffy for something and it shows up here.'));
        return;
      }
      const statusTag = t.status === 'done' ? h('span', { class: 'tag ok' }, icon('check'), 'Done')
        : h('span', { class: 'tag bad' }, t.status === 'stopped' ? 'Stopped' : 'Did not finish');
      const log = t.steps.map((s, i) => (i + 1) + '. ' + s).join('\n');
      detail.replaceChildren(h('div', { class: 'detail' },
        h('h1', { class: 'sel' }, t.title),
        h('div', { class: 'meta' }, statusTag, dayOf(t.started_at) + ' ' + clock(t.started_at), h('span', { class: 'sep' }, '\u00B7'), modeTitle(t.mode),
          t.origin === 'wake' ? h('span', { class: 'sep' }, '\u00B7') : null,
          t.origin === 'wake' ? h('span', { title: 'Heard after the wake word, not typed or said with the talk key. Any voice near the microphone can say the name.' }, 'Heard by voice') : null,
          h('span', { class: 'sep' }, '\u00B7'), t.steps.length + (t.steps.length === 1 ? ' step' : ' steps'), h('span', { class: 'sep' }, '\u00B7'), duration(t.seconds)),
        t.answer ? h('div', { class: 'card sel', style: { 'margin-top': '16px', 'font-size': '13.5px', 'line-height': '1.5' } }, t.answer) : null,
        h('div', { class: 'dsteps' }, t.steps.map((s, i) => h('div', { class: 'dstep' }, h('span', { class: 'n' }, String(i + 1)),
          glyph(i === t.steps.length - 1 && t.status !== 'done' ? 'failed' : 'done'), h('span', { class: 't sel' }, s)))),
        h('div', { class: 'actions' },
          button([icon('play'), 'Replay in Dry-run'], '', () => send({ type: 'replay', task_id: t.id }), { title: 'Runs the same request again as a dry run: it plans and clicks nothing.' }),
          button('Copy log', '', () => send({ type: 'ui_copy', text: t.title + '\n' + log })))));
    });
    window.addEventListener('ff-nav', () => search.focus());
  }

  // ---------------------------------------------------------------- Onboarding

  function OnboardingPage() {
    const STEPS = ['agent', 'share', 'permissions', 'voice', 'practice'];
    const TAB_OF = { agent: 0, share: 0, permissions: 1, voice: 2, practice: -1 };
    const TABS = ['Agent', 'Permissions', 'Voice'];
    let step = 'agent';
    const pills = h('div', { class: 'pills', role: 'img' });
    const top = h('div', { class: 'ob-top' }, drop(22), h('span', { class: 'name' }, 'Heffy'), pills);
    const hero = h('div', { class: 'ob-hero', 'aria-hidden': 'true' });
    const h1 = h('h1');
    const sub = h('div', { class: 'sub' });
    const body = h('div', { class: 'ob-body' });
    const scroll = h('div', { class: 'ob-scroll' }, h('div', { class: 'ob-step' }, h1, sub, body));
    const back = h('button', { class: 'btn', type: 'button', onclick: () => move(-1) }, icon('back'), 'Back');
    const note = h('span', { class: 'note' });
    const skip = h('button', { class: 'link', type: 'button', style: { 'font-size': '13.5px' }, onclick: () => skipStep() }, 'Skip');
    const primary = h('button', { class: 'btn primary big', type: 'button', onclick: () => next() });
    const foot = h('div', { class: 'ob-foot' }, back, h('span', { class: 'grow' }), note, skip, primary);
    root.append(h('div', { class: 'ob' }, top, hero, scroll, foot));

    const COPY = {
      agent: ['Pick your agent', 'It plans every step. Any provider works, or a model on this PC.'],
      share: ['What is sent, and to whom', 'Nothing leaves your PC until you agree.'],
      permissions: ['Let Heffy hear, see and act', 'Windows lets desktop apps see the screen and act. Only the microphone has a switch.'],
      voice: ['Talk to it', 'Hold the keys or say its name, then speak. Below, pick how your voice becomes text.'],
      practice: ['Try it safely', 'Optional. A practice app, right here; nothing on your PC is touched.'],
    };
    const bodies = { agent: AgentStep(), share: ShareStep(), permissions: PermStep(), voice: VoiceStep(), practice: PracticeStep() };
    const heroes = { agent: AgentHero(), share: ShareHero(), permissions: PermHero(), voice: null, practice: practice.hero };
    function draw() {
      const i = STEPS.indexOf(step);
      const tab = TAB_OF[step];
      pills.setAttribute('aria-label', tab < 0 ? 'All three steps done. Practice, optional.' : 'Step ' + (tab + 1) + ' of 3: ' + TABS[tab]);
      pills.replaceChildren(...TABS.map((t, k) => {
        const done = tab < 0 || k < tab;
        return h('span', { class: 'pill' + (k === tab ? ' cur' : '') }, done && k !== tab ? icon('check') : h('b', null, String(k + 1)), t);
      }));
      const hr = heroes[step];
      hero.replaceChildren(...(hr ? [hr.el || hr] : []));
      hero.style.height = hr ? (step === 'practice' ? '196px' : step === 'share' ? '150px' : '132px') : '0px';
      show(hero, !!hr);
      setText(h1, COPY[step][0]);
      setText(sub, COPY[step][1]);
      body.replaceChildren(bodies[step]);
      const stepEl = scroll.firstChild;
      stepEl.classList.remove('ob-step'); void stepEl.offsetWidth; stepEl.classList.add('ob-step');
      scroll.scrollTop = 0;
      show(back, i > 0);
      show(skip, step !== 'share' && step !== 'practice');
      primary.textContent = step === 'share' ? 'I understand' : step === 'practice' ? 'Done' : 'Continue';
      render();
    }
    on((v) => {
      let label = step === 'share' ? 'I understand' : step === 'practice' ? 'Done' : 'Continue';
      let why = step === 'practice' && !S().disclosure_accepted ? 'Agree to what is sent first' : '';
      let skipLabel = 'Skip';
      if (step === 'share') primary.disabled = S().capture_mode === 'private' && !S().private_app;
      else if (step === 'voice') {
        // TASK-VOICE: the step ends with speech to text working and the
        // wake word listening, or off; never half set up.
        const st = wakeStepState(v);
        const problem = sttProblem(S());
        if (st.kind === 'before') label = 'Start listening';
        primary.disabled = !!problem || st.kind === 'busy' || st.kind === 'bad';
        why = problem ? 'Set up speech to text first' : st.kind === 'busy' ? 'Setting up the wake word' : '';
        skipLabel = st.kind === 'busy' || st.kind === 'bad' ? 'Continue without the wake word' : 'Skip voice for now';
      } else primary.disabled = false;
      setText(primary, label);
      setText(note, why);
      setText(skip, skipLabel);
    });
    // Skipping the voice step leaves the wake word off: it would hear the
    // name with no way to turn the request into text.
    function skipStep() {
      if (step === 'voice') {
        if (S().wake_on) save({ wake_on: false });
        if (wakeStepState(V).kind === 'busy' || wakeStepState(V).kind === 'bad') {
          if (wakeModel(V).progress != null) send({ type: 'cancel_speech_model' });
          if (sttProblem(S())) return;
          move(1);
          return;
        }
      }
      move(1, true);
    }
    function move(d, skipping) {
      let i = STEPS.indexOf(step) + d;
      // Skip never passes the disclosure.
      if (skipping && step === 'agent') i = STEPS.indexOf('share');
      i = Math.max(0, Math.min(STEPS.length - 1, i));
      step = STEPS[i];
      draw();
    }
    function next() {
      if (step === 'voice' && S().wake_on && !(V.wake && V.wake.armed)) {
        // Stay: the card shows the download, then listening or why not.
        send({ type: 'wake_setup' });
        return;
      }
      if (step === 'share') send({ type: 'accept_disclosure' });
      if (step === 'practice') {
        save({ onboarded: true });
        send({ type: 'finish_onboarding' });
        return;
      }
      move(1);
    }
    document.addEventListener('keydown', (e) => {
      if (e.target && (e.target.tagName === 'INPUT' || e.target.tagName === 'SELECT')) return;
      if (e.key === 'Escape' && STEPS.indexOf(step) > 0) move(-1);
      if (e.key === 'Enter' && !primary.disabled) next();
    });
    window.addEventListener('ff-nav', (e) => { if (STEPS.includes(e.detail)) { step = e.detail; draw(); } });
    draw();
  }

  function AgentHero() {
    const el = h('div', { style: { position: 'absolute', inset: '0' } });
    const spots = [[150, 22], [330, 14], [520, 26], [70, 78], [250, 84], [430, 76], [600, 82]];
    const pills = PROVIDERS.map((p, i) => {
      const x = h('span', { class: 'hero-pill', style: { left: spots[i][0] + 'px', top: spots[i][1] + 'px' } }, p.t);
      el.append(x);
      return x;
    });
    const d = h('span', { class: 'hero-drop', style: { left: '0px', top: '0px', transition: 'left .6s var(--ease), top .6s var(--ease)' } }, drop(30));
    el.append(d);
    on(() => {
      const p = providerOf(S().provider).preset;
      const i = PROVIDERS.indexOf(p);
      pills.forEach((x, k) => x.classList.toggle('on', k === i));
      if (i >= 0) { d.style.left = (spots[i][0] - 18) + 'px'; d.style.top = (spots[i][1] + 22) + 'px'; d.style.opacity = '1'; } else d.style.opacity = '0';
    });
    return el;
  }

  function AgentStep() {
    const grid = h('div', { class: 'ob-grid', role: 'radiogroup', 'aria-label': 'Provider' });
    const cards = PROVIDERS.map((p) => {
      const c = h('button', { class: 'prov', type: 'button', role: 'radio', onclick: () => save({ provider: p.v + ':' + p.model }) },
        h('span', { class: 'nm' }, p.t), h('span', { class: 'ds' }, p.d));
      grid.append(c);
      return c;
    });
    const demo = h('button', { class: 'prov', type: 'button', role: 'radio', onclick: () => save({ provider: 'fake:demo' }) },
      h('span', { class: 'nm' }, 'Demo'), h('span', { class: 'ds' }, 'Just looking: no key'));
    grid.append(demo);
    const keyBox = h('div', { class: 'ob-card', style: { 'margin-top': '14px' } });
    const keyInput = h('input', { class: 'field mono', type: 'password', placeholder: 'Paste the key', autocomplete: 'off', spellcheck: 'false', style: { flex: '1 1 auto', height: '34px' } });
    const saveObKey = () => {
      const p = providerOf(S().provider).preset;
      if (!p || !p.key || !keyInput.value.trim()) return;
      send({ type: 'save_key', env: p.key, value: keyInput.value.trim() });
      keyInput.value = '';
    };
    const keySave = button('Save key', 'primary', saveObKey);
    keyInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.stopPropagation(); if (!keySave.disabled) saveObKey(); } });
    const model = textField('Model', () => providerOf(S().provider).model, (m) => {
      const p = providerOf(S().provider);
      save({ provider: p.vendor + ':' + m });
    }, { class: 'field mono', style: { width: '100%', height: '34px' } });
    on((v) => {
      const p = providerOf(S().provider);
      cards.forEach((c, i) => c.setAttribute('aria-checked', String(p.preset === PROVIDERS[i])));
      demo.setAttribute('aria-checked', String(p.vendor === 'fake'));
      const pre = p.preset;
      const kids = [];
      if (pre && pre.key) {
        const k = (v.keys || []).find((x) => x.env === pre.key);
        kids.push(h('div', { class: 'row', style: { 'margin-bottom': '10px' } }, h('span', { class: 'ob-label grow' }, pre.t + ' key'),
          k && k.set ? h('span', { class: 'tag ok' }, icon('check'), 'Saved in Credential Manager') : link('Get one at ' + pre.host, () => openUrl(pre.url), 'accent')));
        if (!(k && k.set)) kids.push(h('div', { class: 'row' }, keyInput, keySave));
      } else if (pre) {
        kids.push(h('div', { class: 'callout', style: { 'margin-bottom': '10px', color: '#b4b9c4' } }, pre.t + ' on this PC. No key, no cloud. Install it and download the model once; Heffy never downloads it for you. ',
          link('Get ' + pre.t, () => openUrl(pre.url), 'accent')));
      } else {
        kids.push(h('div', { class: 'callout', style: { color: '#b4b9c4' } }, 'Demo runs on this PC and never acts. It shows a plan and where it would act. Pick a real model to get work done.'));
      }
      if (pre) kids.push(h('div', { class: 'ob-label', style: { margin: '12px 0 6px' } }, 'Model'), model);
      const sig = JSON.stringify([p.vendor, pre && pre.key && (v.keys || []).find((x) => x.env === pre.key)]);
      if (keyBox.dataset.sig !== sig) { keyBox.dataset.sig = sig; keyBox.replaceChildren(...kids); }
    });
    return h('div', null, grid, keyBox);
  }

  function ShareHero() {
    const el = h('div', { style: { position: 'absolute', inset: '0' } });
    el.append(h('div', { class: 'hero-screen', style: { left: '120px', top: '30px', width: '120px', height: '76px' } }));
    const d = h('span', { class: 'hero-drop', style: { left: '166px', top: '50px' } }, drop(28));
    el.append(d, h('div', { class: 'flow', style: { left: '262px', top: '68px', width: '150px' } }));
    const box = h('div', { style: { position: 'absolute', left: '430px', top: '30px', display: 'flex', 'flex-direction': 'column', gap: '8px' } });
    el.append(box);
    on((v) => {
      const r = recipients(S(), false);
      const sig = r.join('|');
      if (box.dataset.sig !== sig) {
        box.dataset.sig = sig;
        box.replaceChildren(...(r.length ? r : ['Stays on this PC']).map((x) => h('span', { class: 'hero-pill', style: { position: 'relative' } }, h('span', { class: 'dot' }), x)));
      }
    });
    return el;
  }

  function ShareStep() {
    const text = h('div', { class: 'grow sel' });
    const card = h('div', { class: 'disclosure' }, h('span', { class: 'ic' }, icon('eye')), text);
    on((v) => {
      const s = S();
      const r = recipients(s, false);
      let t;
      if (!r.length) t = 'Heffy reads your screen, your voice and the text of the app you are using on this PC only, while it is running.';
      else if (s.voice_local) t = 'Heffy sends your screen and the text of the app you are using to ' + listWords(r) + ', while it is running. Your voice stays on this PC.';
      else t = 'Heffy sends your screen, your voice and the text of the app you are using to ' + listWords(r) + ', while it is running.';
      if (s.memory_enabled) t += r.length ? ' A short summary of your recent tasks goes along with each request.' : ' Your recent tasks are remembered on this PC.';
      setText(text, t);
    });
    const appSel = selectEl('App to share', () => {
      const apps = ((V && V.ui && V.ui.apps) || []).slice();
      if (S().private_app && !apps.includes(S().private_app)) apps.unshift(S().private_app);
      return [['', 'Pick an app']].concat(apps.map((a) => [a, a]));
    }, () => S().private_app || '', (a) => save({ private_app: a || null }));
    appSel.style.width = '240px';
    const appRow = h('div', { class: 'row', style: { gap: '12px', 'margin-top': '12px' } }, h('span', { class: 'ob-label', style: { width: '96px' } }, 'App to share'), appSel,
      link('Refresh', () => send({ type: 'ui_apps' })));
    const hint = h('div', { class: 'callout', style: { 'margin-top': '12px', color: '#b4b9c4' } });
    on(() => {
      const priv = S().capture_mode === 'private';
      show(appRow, priv);
      setText(hint, priv ? 'Only that app\u2019s windows are sent; everything else is blacked out, and Heffy reads and acts in that app only.'
        : 'Private mode sends one app only and blacks out the rest. Turn it on here or later in Settings.');
    });
    return h('div', null, card,
      h('div', { class: 'row', style: { gap: '12px', 'margin-top': '16px' } }, h('span', { class: 'ob-label', style: { width: '96px' } }, 'Share'),
        h('div', { style: { width: '360px' } }, segments('Share', [{ v: 'full', t: 'Whole screen' }, { v: 'private', t: 'Private mode: one app' }], () => S().capture_mode, (m) => save({ capture_mode: m })))),
      appRow, hint);
  }

  function PermHero() {
    const el = h('div', { style: { position: 'absolute', inset: '0', display: 'flex', 'align-items': 'center', 'justify-content': 'center', gap: '56px' } });
    const items = [['mic', 'Hear'], ['monitor', 'See'], ['hand', 'Act']].map(([ic, t]) => {
      const badge = h('span', { style: { position: 'absolute', right: '-6px', bottom: '-6px', width: '20px', height: '20px', 'border-radius': '50%', display: 'flex', 'align-items': 'center', 'justify-content': 'center', color: '#fff' } });
      const tile = h('div', { style: { position: 'relative', width: '58px', height: '58px', 'border-radius': '16px', background: 'rgba(255,255,255,.1)', border: '1px solid rgba(255,255,255,.2)', display: 'flex', 'align-items': 'center', 'justify-content': 'center' } }, icon(ic), badge);
      tile.firstChild.style.width = '24px'; tile.firstChild.style.height = '24px';
      el.append(h('div', { style: { display: 'flex', 'flex-direction': 'column', 'align-items': 'center', gap: '8px', 'font-weight': '600', 'font-size': '13px' } }, tile, t));
      return badge;
    });
    on((v) => {
      const ok = [((v.ui && v.ui.mic_access) || 'unknown') !== 'denied', true, true];
      items.forEach((b, i) => { b.style.background = ok[i] ? '#1f9e69' : '#c9384f'; b.replaceChildren(icon(ok[i] ? 'check' : 'x')); b.firstChild.style.width = '11px'; b.firstChild.style.height = '11px'; });
    });
    return el;
  }

  function PermStep() {
    const box = h('div', { style: { display: 'flex', 'flex-direction': 'column', gap: '10px' } });
    on((v) => {
      const a = (v.ui && v.ui.mic_access) || 'unknown';
      const sig = a;
      if (box.dataset.sig === sig) return;
      box.dataset.sig = sig;
      const micOk = a !== 'denied';
      const card = (ic, name, why, ok, extra) => h('div', { class: 'ob-card' + (!ok ? ' on' : '') },
        h('div', { class: 'perm' }, h('span', { class: 'ic' }, icon(ic)), h('div', { class: 'grow' }, h('div', { class: 'nm' }, name), h('div', { class: 'why' }, why)),
          ok ? h('span', { class: 'tag ok' }, icon('check'), 'Allowed') : h('span', { class: 'tag warn' }, 'Next'), extra || null));
      box.replaceChildren(
        card('mic', 'Microphone', micOk ? 'Hears you while you hold the talk keys.' : 'Turn on \u201CLet desktop apps access your microphone\u201D in Windows Settings.', micOk,
          micOk ? null : button('Open Settings', 'primary', () => openUrl('ms-settings:privacy-microphone'))),
        card('monitor', 'See the screen', 'Sees your screen so it knows where to click. Windows needs no switch for this; you agreed to what is sent on the last page.', true),
        card('hand', 'Press buttons and type', 'Works in your apps and stops the moment you touch the mouse. Apps running as administrator stay out of reach unless Heffy runs as administrator too.', true));
    });
    return box;
  }

  // The onboarding's wake word box and what happened after Continue
  // (TASK-VOICE 1): downloading, listening, or exactly why not, with a retry.
  function wakeStepState(v) {
    const s = S();
    const w = v.wake || {};
    const m = wakeModel(v);
    if (!s.wake_on) return { kind: 'off' };
    if (!w.armed) return { kind: 'before' };
    if ((v.ui && v.ui.mic_access) === 'denied') return { kind: 'bad', text: 'Windows blocks the microphone for desktop apps, so Heffy cannot listen for its name.', fix: 'mic' };
    if (m.progress != null) return { kind: 'busy', text: 'Downloading the name detector', progress: m.progress };
    if (m.error) return { kind: 'bad', text: 'The name detector did not download. ' + m.error, fix: 'retry' };
    if (w.error) return { kind: 'bad', text: w.error, fix: 'retry' };
    if (w.listening || w.heard) return { kind: 'ok', text: 'Listening for \u201C' + (s.wake_word || 'Heffy') + '\u201D. The Heffy icon in the tray now has a red dot.' };
    if (w.paused) return { kind: 'busy', text: 'Paused while Windows is locked. It listens again when you are back.' };
    if (m.checking) return { kind: 'busy', text: 'Checking the name detector' };
    if (!m.installed) return { kind: 'bad', text: 'The name detector is not on this PC yet.', fix: 'retry' };
    if (v.brain.state === 'failed' || v.brain.state === 'foreign' || v.brain.state === 'stopped') return { kind: 'bad', text: 'Heffy\u2019s brain is not running, so nothing listens yet. ' + (v.brain.detail || ''), fix: 'brain' };
    if (v.brain.state !== 'ready') return { kind: 'busy', text: 'Starting Heffy\u2019s brain' };
    return { kind: 'busy', text: 'Starting to listen' };
  }

  function VoiceStep() {
    const keysRow = h('div', { class: 'bigkeys' });
    on((v) => {
      const talk = (v.ui && v.ui.talk) || fmtShortcut(S().talk_shortcut);
      if (keysRow.dataset.k === talk) return;
      keysRow.dataset.k = talk;
      const caps = [];
      partsOf(talk).forEach((p, i) => { if (i) caps.push(h('span', { class: 'faint' }, '+')); caps.push(h('span', { class: 'keycap' }, p)); });
      keysRow.replaceChildren('Hold', ...caps, 'to talk, in any app.');
    });

    // The wake word: a checked box, one line, then what happened.
    const box = h('button', { class: 'check', type: 'button', role: 'checkbox', 'aria-labelledby': 'wake-box-t', onclick: () => save({ wake_on: !S().wake_on }) }, icon('check'));
    const title = h('div', { class: 't', id: 'wake-box-t' });
    const line = h('div', { class: 'd' }, 'The microphone listens on this PC for the name only, and nothing leaves your computer until you say it. While it listens, the Heffy icon in the tray has a red dot.');
    const status = h('div', { class: 'wake-status', role: 'status' });
    const obWakeAudio = h('div');
    on((v) => {
      box.setAttribute('aria-checked', String(!!S().wake_on));
      setText(title, 'Wake word: say \u201C' + (S().wake_word || 'Heffy') + ', \u2026\u201D to start');
      const st = wakeStepState(v);
      const m = wakeModel(v);
      const sig = JSON.stringify([st, m.installed, sizeText(m.size_mb)]);
      if (status.dataset.sig !== sig) {
        status.dataset.sig = sig;
        status.className = 'wake-status ' + st.kind;
        let kids = [];
        if (st.kind === 'before') {
          kids = [h('span', { class: 'faint' }, m.installed ? 'It starts listening when you continue.' : 'When you continue, Heffy downloads the name detector (' + sizeText(m.size_mb) + ') and starts listening.')];
        } else if (st.kind === 'busy') {
          const pct = st.progress != null ? Math.round(st.progress * 100) : null;
          kids = [h('span', { class: 'spinner' }), h('span', { class: 'grow' }, st.text + (pct != null ? ', ' + pct + '% of ' + sizeText(m.size_mb) : '') + '\u2026')];
          if (pct != null) kids.push(h('div', { class: 'progress', role: 'progressbar', 'aria-valuenow': String(pct), 'aria-valuemin': '0', 'aria-valuemax': '100' }, h('i', { style: { width: pct + '%' } })));
        } else if (st.kind === 'ok') {
          kids = [icon('check'), h('span', { class: 'grow' }, st.text)];
        } else if (st.kind === 'bad') {
          const fix = st.fix === 'mic' ? button('Open Windows Settings', 'small', () => openUrl('ms-settings:privacy-microphone'))
            : st.fix === 'brain' ? button('Try again', 'small', () => send({ type: 'retry_brain' }))
              : button('Try again', 'small', () => send({ type: 'wake_setup' }));
          kids = [icon('warn'), h('span', { class: 'grow sel' }, st.text), fix];
        }
        status.replaceChildren(...kids);
        show(status, kids.length > 0);
      }
      const sig2 = JSON.stringify([v.wake && v.wake.audio_to, v.wake && v.wake.local_offer]);
      if (obWakeAudio.dataset.k !== sig2) {
        obWakeAudio.dataset.k = sig2;
        const el = wakeAudio(v);
        obWakeAudio.replaceChildren(...(el ? [el] : []));
      }
    });
    const wake = h('div', { class: 'ob-card wake-card' + '' },
      h('div', { class: 'sw-row' }, box, h('div', { class: 'grow' }, title, line)), status, obWakeAudio);
    on(() => wake.classList.toggle('on', !!S().wake_on));

    const lang = languageSelect();
    lang.style.width = '220px';
    const sttHead = h('div', { class: 'row', style: { margin: '22px 0 0', gap: '12px' } },
      h('div', { class: 'grow' }, h('div', { class: 'ob-label' }, 'Speech to text'),
        h('div', { class: 'faint', style: { 'font-size': '12.5px', 'margin-top': '2px' } }, 'How Heffy turns what you say into text.')),
      h('span', { class: 'caption' }, 'I speak'), lang);

    const speak = h('div', { class: 'ob-card', style: { 'margin-top': '16px' } }, h('div', { class: 'sw-row' },
      h('div', { class: 'grow' }, h('div', { class: 't' }, 'Also speak replies'), h('div', { class: 'd' }, 'Off by default. Answers are always written on screen; this reads them out loud too.')),
      switchEl('Also speak replies', () => S().voice_on, (x) => save({ voice_on: x }))));
    return h('div', null, keysRow, h('div', { style: { height: '16px' } }), wake, sttHead, SttPicker(true), speak);
  }

  // The practice run: Background mode on a directory drawn in the window.
  const practice = (() => {
    const field = h('div', { class: 'sfield' }, h('span', { class: 'ph', style: { color: '#8c919c' } }, 'Search people'));
    const btn = h('div', { class: 'sbtn' }, 'Search');
    const res = h('div', { class: 'res' }, h('span', { class: 'av' }), h('div', null, h('div', { style: { 'font-weight': '600' } }, 'Jev Lindqvist'), h('div', { style: { color: '#50555f', 'font-size': '12px' } }, 'Product Design \u00B7 Stockholm')));
    const lbl = h('span', { class: 'lbl' }, h('span', { class: 'dot' }), h('span', { class: 'w' }, 'Idle'));
    const buddy = h('div', { class: 'buddy', style: { left: '560px', top: '120px' } }, drop(26), lbl);
    const stage = h('div', { class: 'stage' }, h('div', { class: 'bar' }, h('i'), h('i'), h('i'), h('span', { style: { 'margin-left': '8px' } }, 'Team Directory')),
      h('div', { class: 'body' }, field, btn), res);
    const el = h('div', { style: { position: 'absolute', inset: '0' } }, stage, buddy);
    const caption = h('span', { style: { 'font-size': '14px', 'font-weight': '500', color: '#b4b9c4' } }, 'Watch it search a practice app.');
    let timer = null;
    const say = (t, w) => { setText(caption, t); setText(lbl.lastChild, w); };
    function reset() {
      field.className = 'sfield';
      field.replaceChildren(h('span', { style: { color: '#8c919c' } }, 'Search people'));
      btn.className = 'sbtn';
      res.classList.remove('show');
    }
    function run() {
      clearTimeout(timer);
      reset();
      const steps = [
        () => { say('You said: search the directory for Jev.', 'Listening'); buddy.style.left = '520px'; buddy.style.top = '110px'; },
        () => { say('Clicking the search field', 'Working'); buddy.style.left = '170px'; buddy.style.top = '66px'; },
        () => { field.className = 'sfield focus'; field.replaceChildren(h('span', null, 'Jev'), h('span', { class: 'caret' })); say('Typing Jev', 'Working'); },
        () => { say('Pressing Search', 'Working'); buddy.style.left = '575px'; buddy.style.top = '66px'; },
        () => { btn.className = 'sbtn press'; },
        () => { btn.className = 'sbtn'; res.classList.add('show'); field.className = 'sfield'; say('Done. Your pointer never moved.', 'Done'); },
      ];
      let i = 0;
      const tick = () => { steps[i++](); if (i < steps.length) timer = setTimeout(tick, i === 4 ? 900 : 1000); };
      tick();
    }
    return { hero: el, caption, run };
  })();

  function PracticeStep() {
    const runBtn = button([icon('play'), 'Show me'], '', () => { practice.run(); runBtn.lastChild.textContent = 'Run again'; });
    const modeSeg = segments('Mode', [{ v: 'background', t: 'Background: acts for you' }, { v: 'guide', t: 'Guide: points, you click' }], () => V.mode, (m) => send({ type: 'set_mode', mode: m }));
    const ask = h('span');
    on(() => setText(ask, S().confirm_risky ? 'It asks first before sends, deletes, purchases, payments and passwords.' : 'Asking first is off. Turn it on in Settings > General.'));
    const openLine = h('div', { class: 'safety-row' });
    on((v) => {
      const open = (v.ui && v.ui.open) || fmtShortcut(S().open_shortcut);
      if (openLine.dataset.k === open) return;
      openLine.dataset.k = open;
      openLine.replaceChildren(h('span', { class: 'lead', style: { width: 'auto' } }, keycaps(partsOf(open))), h('span', null, 'opens Heffy from any app, even when the tray icon is hidden.'));
    });
    const switches = h('div', { class: 'ob-card' },
      h('div', { class: 'sw-row' }, h('div', { class: 'grow' }, h('div', { class: 't' }, 'Open Heffy when I sign in')), switchEl('Open Heffy when I sign in', () => S().launch_at_login, (x) => save({ launch_at_login: x }))),
      h('div', { class: 'sw-row' }, h('div', { class: 'grow' }, h('div', { class: 't' }, 'Remember my recent tasks'), h('div', { class: 'd' }, 'Kept on this PC. A short summary goes with each request.')),
        switchEl('Remember my recent tasks', () => S().memory_enabled, (x) => save({ memory_enabled: x }))));
    return h('div', { style: { display: 'flex', 'flex-direction': 'column', gap: '14px' } },
      h('div', { class: 'row', style: { gap: '14px' } }, runBtn, practice.caption),
      h('div', { class: 'row', style: { gap: '12px' } }, h('span', { class: 'ob-label' }, 'Mode'), h('div', { style: { width: '420px' } }, modeSeg)),
      h('div', { class: 'safety-row' }, h('span', { class: 'lead' }, keycaps(['Esc', 'Esc'])), 'Press Esc twice to stop everything, any time.'),
      h('div', { class: 'safety-row' }, h('span', { class: 'lead' }, icon('hand')), ask),
      switches, openLine);
  }

  // ---------------------------------------------------------------- start

  function onMessage(m) {
    if (!m || typeof m !== 'object') return;
    if (m.type === 'view') {
      V = m;
      DRAFT = Object.assign({}, m.settings);
      render();
      if (!painted) {
        painted = true;
        // A hidden window gets no animation frames: say so once the DOM is built.
        setTimeout(() => send({ type: 'ui_painted' }), 0);
      }
    } else if (m.type === 'ui_shown') {
      window.dispatchEvent(new Event('ff-shown'));
    } else if (m.type === 'ui_nav') {
      window.dispatchEvent(new CustomEvent('ff-nav', { detail: m.to }));
    }
  }

  // Nothing draws before the first view: every builder reads V lazily.
  const build = { panel: Panel, settings: SettingsPage, history: HistoryPage, onboarding: OnboardingPage }[PAGE];
  let built = false;
  function first(m) {
    if (!built && m && m.type === 'view') { V = m; DRAFT = Object.assign({}, m.settings); built = true; build(); }
    onMessage(m);
  }
  if (WV) WV.addEventListener('message', (e) => first(e.data));
  document.addEventListener('contextmenu', (e) => { if (!(e.target && e.target.closest && e.target.closest('input, textarea, .sel'))) e.preventDefault(); });
  document.addEventListener('dragover', (e) => e.preventDefault());
  document.addEventListener('drop', (e) => e.preventDefault());
  window.addEventListener('wheel', (e) => { if (e.ctrlKey) e.preventDefault(); }, { passive: false });
  send({ type: 'ui_ready' });
})();
