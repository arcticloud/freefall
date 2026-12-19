(function(){
// hero: captions, keys and ticks follow the recorded demo
const v=document.getElementById('film'),keys=document.getElementById('keys'),cap=document.getElementById('cap'),ticks=[...document.querySelectorAll('#ticks b')];
const order=['listen','think','work','ask','done'];
if(v){
 bindFilm(v,(p,t)=>{
  if(keys)keys.classList.toggle('down',p.k==='listen'||(p.k==='hold'&&t>1.6&&t<12));
  cap.innerHTML=`<span class="stk round${p.k==='ask'?' rose':''}">${p.cap}</span>`;
  const i=order.indexOf(p.k);ticks.forEach((b,j)=>b.classList.toggle('on',i>=0&&j<=i));
 });
 // pause the loop when it's off screen
 new IntersectionObserver(es=>es.forEach(e=>{if(e.isIntersecting){v.play().catch(()=>{})}else{v.pause()}})).observe(v);
}
// papers drift a little against the pointer
const st=document.getElementById('stage');
if(st&&matchMedia('(hover:hover) and (prefers-reduced-motion:no-preference)').matches){
 st.addEventListener('pointermove',e=>{const r=st.getBoundingClientRect();const x=(e.clientX-r.left)/r.width-.5,y=(e.clientY-r.top)/r.height-.5;
  st.querySelectorAll('[data-depth]').forEach(el=>{const d=+el.dataset.depth,base=el.classList.contains('pk')?3:-3;
   el.style.transform=`translate(${(x*d).toFixed(1)}px,${(y*d).toFixed(1)}px) rotate(${base}deg)`})});
 st.addEventListener('pointerleave',()=>st.querySelectorAll('[data-depth]').forEach(el=>el.style.transform=''));
}
// copy the download link on a phone, to open it later on the PC
document.addEventListener('click',async e=>{const b=e.target.closest('[data-copy]');if(!b)return;
 const s=b.querySelector('span'),o=s.textContent;
 try{await navigator.clipboard.writeText(b.dataset.copy);s.textContent='Copied, open it on your PC'}catch(_){s.textContent=b.dataset.copy}
 setTimeout(()=>s.textContent=o,2400)});
// modes: a small Mail window where "You" and the companion act differently per mode
const sc=document.getElementById('scene');if(!sc)return;
const me=document.getElementById('me'),bd=document.getElementById('bd'),send=document.getElementById('send'),ghost=document.getElementById('ghost'),arr=document.getElementById('arr'),ml=document.getElementById('mline');
const lines={dry:"It shows what it would do, and doesn't touch a thing.",bg:"It works in one app while you keep working, and your pointer stays where it is.",guide:"It points and draws on the screen, and you do the clicking.",drive:"It takes the mouse and keyboard and does it the way you would."};
let mt=[],cur='dry',seen=false;
const P=el=>{const s=sc.getBoundingClientRect(),r=el.getBoundingClientRect();return{x:r.left-s.left+r.width/2,y:r.top-s.top+r.height/2,w:r.width,h:r.height,l:r.left-s.left,t:r.top-s.top}};
const mv=(el,x,y)=>el.style.transform=`translate(${x}px,${y}px)`;
const sa=(ms,f)=>mt.push(setTimeout(f,ms));
function run(m){mt.forEach(clearTimeout);mt=[];cur=m;ml.textContent=lines[m];ghost.style.opacity=0;arr.classList.remove('on');send.classList.remove('press');
 const s=sc.getBoundingClientRect(),t=P(send),home={x:s.width*.16,y:s.height*.74};
 mv(me,home.x,home.y);mv(bd,s.width*.4,s.height*.42);bd.style.opacity=1;
 if(m==='dry'){sa(500,()=>mv(bd,t.x+8,t.y+4));sa(1400,()=>Object.assign(ghost.style,{left:t.l-6+'px',top:t.t-6+'px',width:t.w+12+'px',height:t.h+12+'px',opacity:1}))}
 if(m==='bg'){sa(400,()=>mv(me,home.x+30,home.y-10));sa(500,()=>mv(bd,t.x+8,t.y+4));sa(1400,()=>send.classList.add('press'));sa(1550,()=>send.classList.remove('press'));sa(1800,()=>mv(me,home.x,home.y+4))}
 if(m==='guide'){sa(400,()=>mv(bd,s.width*.28,s.height*.8));sa(900,()=>arr.classList.add('on'));sa(1900,()=>mv(me,t.x+6,t.y+6));sa(2800,()=>send.classList.add('press'));sa(2950,()=>send.classList.remove('press'))}
 if(m==='drive'){bd.style.opacity=0;sa(500,()=>mv(me,t.x+6,t.y+6));sa(1500,()=>send.classList.add('press'));sa(1650,()=>send.classList.remove('press'))}
 sa(4400,()=>run(cur));
}
const tabs=[...document.querySelectorAll('.seg button')];
tabs.forEach((b,i)=>{b.addEventListener('click',()=>{tabs.forEach(x=>x.setAttribute('aria-selected',x===b));run(b.dataset.m)});
 b.addEventListener('keydown',e=>{const d=e.key==='ArrowRight'?1:e.key==='ArrowLeft'?-1:0;if(!d)return;const n=tabs[(i+d+tabs.length)%tabs.length];n.focus();n.click()})});
new IntersectionObserver(es=>{if(es[0].isIntersecting&&!seen){seen=true;run(cur)}}).observe(sc);
addEventListener('resize',()=>{if(seen)run(cur)});
})();
