const fs=require('node:fs');
const assert=require('node:assert/strict');
const vm=require('node:vm');
const src=fs.readFileSync(require.resolve('../youtube-extension/content.js'),'utf8');
let ms=0;
const video=Object.assign(new EventTarget(), {
  duration:18000, currentTime:14400, paused:false, ended:false, seeking:false, readyState:4, playbackRate:1.5,
});
const ctx={
  AbortController, performance:{now:()=>ms}, HTMLMediaElement:{HAVE_FUTURE_DATA:3},
  document:{getElementById:()=>null,querySelector:()=>null,title:'test'},
  location:{hostname:'www.youtube.com',pathname:'/watch'}, navigator:{}, verifiedMeta:{},
  getVideoId:()=> 'test', findMainVideo:()=>video, unbindVideoEvents(){}, boundVideoEl:null,
  boundVideoAbort:null, pausedAtMs:0, playbackSample:null,
};
vm.runInNewContext(src.slice(src.indexOf('  function bindVideoEvents'),src.indexOf('  function pushUpdate(')),ctx);
const calls=[];
ctx.pushUpdate=(_,snap=false)=>{
  const s=ctx.readMediaState();
  calls.push([s.isPlaying,snap]);
  ctx.playbackSample={playing:s.isPlaying,at:ms,rate:s.playbackRate,position:s.position};
};
ctx.pushUpdate();
const fire=t=>video.dispatchEvent(new Event(t));
for(let i=0;i<3600;i++){ms+=500;video.currentTime+=0.75;fire('timeupdate')}
assert.equal(calls.length,1);
video.readyState=2;fire('waiting');ms+=11000;fire('timeupdate');video.readyState=4;fire('playing');
assert.deepEqual(calls.slice(1),[[false,false],[true,false]]);
ms+=500;video.currentTime+=0.45;fire('timeupdate');
ms+=500;video.currentTime+=1.05;fire('timeupdate');
assert.deepEqual(calls.slice(3),[[true,true],[true,true]]);
video.seeking=true;fire('timeupdate');assert.equal(calls.length,5);
video.seeking=false;fire('seeked');assert.equal(calls.length,6);
console.log('Playback checks passed');
