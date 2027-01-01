"use strict";
const D=JSON.parse(document.getElementById('data').textContent);
// A kind is [label, colour, lays plastic, takes its tool's colour]; a path is [kind, tool, points, widths, heights].
const L=D.layers,K=D.kinds,lo=D.lo,hi=D.hi;
const cv=document.getElementById('c'),ctx=cv.getContext('2d');
const sl=document.getElementById('layer');sl.max=Math.max(0,L.length-1);sl.value=sl.max;
const show=K.map(k=>k[2]);let iso=false,below=true,yaw=-0.785,pitch=0.6,zoom=1,panX=0,panY=0;
const roles=document.getElementById('roles');
K.forEach((k,i)=>{const used=L.some(l=>l.p.some(p=>p[0]===i));if(!used)return;const lb=document.createElement('label');lb.className='role';
const cb=document.createElement('input');cb.type='checkbox';cb.checked=show[i];cb.onchange=()=>{show[i]=cb.checked;draw()};
const sw=document.createElement('span');sw.className='sw';sw.style.background=k[1];lb.append(cb,sw,document.createTextNode(' '+k[0]));roles.append(lb)});
const st=document.getElementById('stats');for(const [a,b] of D.stats){const tr=st.insertRow();tr.insertCell().textContent=a;tr.insertCell().textContent=b}
const rk=document.getElementById('risks');if(!D.risks.length)rk.textContent='None reported';
D.risks.forEach(r=>{const d=document.createElement('div');d.className='risk';d.textContent=r.k+': '+r.d;d.onclick=()=>{let best=0;L.forEach((l,i)=>{if(l.z>=r.z0-1e-6&&Math.abs(l.z-r.z0)<Math.abs(L[best].z-r.z0))best=i});sl.value=best;draw()};r.el=d;rk.append(d)});
function color(p){const k=K[p[0]];return D.tools.length>1&&k[3]?D.tools[p[1]%D.tools.length]:k[1]}
function fit(){const r=cv.getBoundingClientRect(),dpr=window.devicePixelRatio||1;cv.width=r.width*dpr;cv.height=r.height*dpr;ctx.setTransform(dpr,0,0,dpr,0,0);return r}
const cx=(hi[0]-lo[0])/2,cy=(hi[1]-lo[1])/2,cz=(hi[2]+lo[2])/2;
function proj(x,y,z){if(!iso)return[x-cx,cy-y];const X=x-cx,Y=y-cy,Z=z-cz;const c=Math.cos(yaw),s=Math.sin(yaw);
const xr=X*c-Y*s,yr=X*s+Y*c;return[xr,yr*Math.sin(pitch)-Z*Math.cos(pitch)]}
function draw(){const r=fit();ctx.fillStyle=getComputedStyle(document.body).getPropertyValue('--bg');ctx.fillRect(0,0,r.width,r.height);
const li=+sl.value,l=L[li];if(!l)return;
const ext=Math.max(hi[0]-lo[0],hi[1]-lo[1],iso?hi[2]-lo[2]:0,1);const sc=Math.min(r.width,r.height)/ext*0.82*zoom;
ctx.save();ctx.translate(r.width/2+panX,r.height/2+panY);ctx.scale(sc,sc);ctx.lineCap='round';ctx.lineJoin='round';
const from=iso&&below?0:li;let segs=0,vol=0;
for(let k=from;k<=li;k++){const ly=L[k],fade=iso&&k<li?0.55:1;
 for(const p of ly.p){if(!show[p[0]])continue;const extrudes=K[p[0]][2],pts=p[2],w=p[3],zz=p[4];ctx.strokeStyle=color(p);ctx.globalAlpha=(extrudes?0.92:0.5)*fade;
  for(let j=0;j+3<pts.length;j+=2){const a=proj(pts[j]/100,pts[j+1]/100,zz?zz[j/2]/100:ly.z),b=proj(pts[j+2]/100,pts[j+3]/100,zz?zz[j/2+1]/100:ly.z);
   const wi=w[j/2]/1000;ctx.lineWidth=extrudes?Math.max(wi,0.5/sc):0.6/sc;ctx.setLineDash(extrudes?[]:[3/sc,3/sc]);ctx.beginPath();ctx.moveTo(a[0],a[1]);ctx.lineTo(b[0],b[1]);ctx.stroke();
   if(k===li&&extrudes){segs++;vol+=wi*Math.hypot(pts[j+2]-pts[j],pts[j+3]-pts[j+1])/100}}}}
ctx.globalAlpha=1;ctx.setLineDash([]);
for(const rr of D.risks){const on=l.z>=rr.z0-1e-6&&l.z<=rr.z1+0.5;rr.el.classList.toggle('cur',on);if(!on||rr.x===null)continue;const a=proj(rr.x-lo[0],rr.y-lo[1],l.z);
 ctx.strokeStyle='#fa5252';ctx.lineWidth=2/sc;ctx.beginPath();ctx.arc(a[0],a[1],10/sc,0,6.2832);ctx.stroke()}
ctx.restore();document.getElementById('lbl').textContent=(li+1)+'/'+L.length+'  z '+l.z.toFixed(3)+' mm';
document.getElementById('hud').textContent='layer '+l.i+' · '+segs+' extruding segments · bead area '+vol.toFixed(1)+' mm² · '+(iso?'drag to orbit, wheel to zoom':'drag to pan, wheel to zoom')}
sl.oninput=draw;window.onresize=draw;
document.getElementById('mode').onclick=e=>{iso=!iso;e.target.classList.toggle('on',iso);panX=panY=0;draw()};
document.getElementById('below').onclick=e=>{below=!below;e.target.classList.toggle('on',below);draw()};
let drag=null;cv.onpointerdown=e=>{drag=[e.clientX,e.clientY];cv.setPointerCapture(e.pointerId)};cv.onpointerup=()=>drag=null;
cv.onpointermove=e=>{if(!drag)return;const dx=e.clientX-drag[0],dy=e.clientY-drag[1];drag=[e.clientX,e.clientY];
 if(iso){yaw+=dx*0.01;pitch=Math.min(1.5,Math.max(0.05,pitch+dy*0.01))}else{panX+=dx;panY+=dy}draw()};
cv.onwheel=e=>{e.preventDefault();zoom*=Math.exp(-e.deltaY*0.0015);draw()};
window.onkeydown=e=>{if(e.key==='ArrowUp'||e.key==='ArrowRight'){sl.value=Math.min(+sl.max,+sl.value+1);draw()}if(e.key==='ArrowDown'||e.key==='ArrowLeft'){sl.value=Math.max(0,+sl.value-1);draw()}};
draw();
