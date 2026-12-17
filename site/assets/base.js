// Icon sprite (Lucide paths, ISC) + torn paper edges. No dependencies.
(function(){
const P={
 down:'<path d="M12 4v12M6 11l6 6 6-6"/><path d="M4 20h16"/>',
 star:'<path d="M12 3l2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z"/>',
 gh:'<path d="M15 22v-4a4.8 4.8 0 0 0-1-3.5c3 0 6-2 6-5.5.1-1.3-.3-2.5-1-3.5.3-1.1.3-2.4 0-3.5 0 0-1 0-3 1.5-2.6-.5-5.4-.5-8 0C6 2 5 2 5 2c-.3 1.1-.3 2.4 0 3.5A5.4 5.4 0 0 0 4 9c0 3.5 3 5.5 6 5.5-.4.5-.7 1-.8 1.6-.2.6-.2 1.2-.2 1.9v4"/><path d="M9 18c-4.5 2-5-2-7-2"/>',
 mic:'<rect x="9" y="2" width="6" height="12" rx="3"/><path d="M19 10v1a7 7 0 0 1-14 0v-1M12 18v4"/>',
 eye:'<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
 click:'<path d="M9 9l5 12 1.8-5.2L21 14z"/><path d="M7.2 2.2 8 5.1M5.1 8 2.2 7.2M14 4.1 12 6.2M6.2 12 4.1 14"/>',
 lock:'<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>',
 key:'<circle cx="7.5" cy="15.5" r="5.5"/><path d="m21 2-9.6 9.6M15.5 7.5l3 3L22 7l-3-3"/>',
 shield:'<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/>',
 stop:'<rect x="5" y="5" width="14" height="14" rx="2"/>',
 cpu:'<rect x="4" y="4" width="16" height="16" rx="2"/><rect x="9" y="9" width="6" height="6"/><path d="M9 1v3M15 1v3M9 20v3M15 20v3M20 9h3M20 14h3M1 9h3M1 14h3"/>',
 arrow:'<path d="M5 12h14M12 5l7 7-7 7"/>',
 out:'<path d="M7 7h10v10"/><path d="M7 17 17 7"/>',
 check:'<path d="M20 6 9 17l-5-5"/>',
 x:'<path d="M18 6 6 18M6 6l12 12"/>',
 window:'<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M2 9h20"/>',
 hand:'<path d="M18 11V6a2 2 0 0 0-4 0v5M14 10V4a2 2 0 0 0-4 0v6M10 10.5V6a2 2 0 0 0-4 0v8"/><path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.9-6-2.4l-3.6-3.6a2 2 0 0 1 2.8-2.8L7 15"/>',
};
const s=Object.entries(P).map(([k,v])=>`<symbol id="i-${k}" viewBox="0 0 24 24">${v}</symbol>`).join('');
document.body.insertAdjacentHTML('afterbegin',`<svg width="0" height="0" style="position:absolute" aria-hidden="true">${s}</svg>`);
function tear(){let seed=7;const r=()=>{seed=(seed*16807)%2147483647;return seed/2147483647};
 document.querySelectorAll('.torn').forEach((el,k)=>{seed=11+k*97;const pts=[];const A=4.5,S=7;
  const w=el.offsetWidth,h=el.offsetHeight;if(!w||!h)return;
  for(let x=0;x<=w;x+=S+r()*5)pts.push([x,r()*A]);
  for(let y=0;y<=h;y+=S+r()*5)pts.push([w-r()*A,y]);
  for(let x=w;x>=0;x-=S+r()*5)pts.push([x,h-r()*A]);
  for(let y=h;y>=0;y-=S+r()*5)pts.push([r()*A,y]);
  el.style.clipPath='polygon('+pts.map(p=>p[0].toFixed(1)+'px '+p[1].toFixed(1)+'px').join(',')+')';});}
tear();let t;addEventListener('resize',()=>{clearTimeout(t);t=setTimeout(tear,150)});
})();
