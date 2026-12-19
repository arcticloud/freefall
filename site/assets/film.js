// Ties captions, the spoken cue and step rows to the hero video's clock.
// Phases follow the real overlay demo the video was recorded from.
window.FILM=[
 {t:0,   k:'hold',  cap:'“Heffy, find the report”'},
 {t:2.1, k:'listen',cap:'Say what you need'},
 {t:5.0, k:'think', cap:'It reads the screen'},
 {t:6.7, k:'work',  cap:'It finds the right spot'},
 {t:10.2,k:'ask',   cap:'Risky step? It asks first'},
 {t:11.6,k:'done',  cap:'Done'},
 {t:12.9,k:'hold',  cap:'“Heffy, find the report”'}
];
window.filmPhase=function(time){let p=FILM[0];for(const f of FILM){if(time>=f.t)p=f}return p};
window.bindFilm=function(video,onPhase){let last=null;
 const tick=()=>{const p=filmPhase(video.currentTime);if(p!==last){last=p;onPhase(p,video.currentTime)}
  requestAnimationFrame(tick)};requestAnimationFrame(tick)};
