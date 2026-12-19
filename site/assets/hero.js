/* hero: short job labels for the dock, and the one-line headline fitted to the row */
(() => {
  const L = {invoices: 'Invoices to Anna', wake: 'Wake it by voice', background: 'Chart while I type', safety: 'Pay, but ask first'};
  const label = () => { for (const k in L) { const b = document.querySelector('#chip-' + k + ' .tj-tx b'); if (b) b.textContent = L[k]; } };
  const fit = () => {
    const h = document.querySelector('.tb-h'), s = h && h.firstElementChild; if (!s) return;
    if (matchMedia('(max-width:760px)').matches) { s.style.transform = ''; h.style.height = ''; return; }
    s.style.transform = 'none'; const k = h.clientWidth * .95 / s.scrollWidth;
    s.style.transform = 'scale(' + k + ')'; h.style.height = (s.offsetHeight * k) + 'px';
  };
  const go = () => { label(); fit(); };
  document.readyState === 'loading' ? addEventListener('DOMContentLoaded', go) : go();
  setTimeout(label, 0); addEventListener('resize', fit); document.fonts && document.fonts.ready.then(fit);
})();
