(function(){
  var root=document.documentElement, btn=document.getElementById('btnTheme');
  var mq=window.matchMedia('(prefers-color-scheme: dark)');
  function current(){ return root.dataset.theme || (mq.matches ? 'dark' : 'light'); }
  function sync(){ var t=current(); if(btn){ btn.dataset.theme=t;
    btn.setAttribute('aria-label', t==='dark' ? 'Switch to light theme' : 'Switch to dark theme'); }
    document.dispatchEvent(new CustomEvent('ink-theme',{detail:t})); }
  if(btn) btn.addEventListener('click',function(){ var n=current()==='dark'?'light':'dark';
    root.dataset.theme=n; try{localStorage.setItem('ink:theme',n)}catch(e){} sync(); });
  mq.addEventListener('change',sync); sync();
})();
(function(){
  var root=document.documentElement, drawer=document.getElementById('detail');
  var views=document.querySelectorAll('[data-view-set]');
  function setView(view){ root.dataset.view=view;
    views.forEach(function(b){ b.setAttribute('aria-pressed', String(b.getAttribute('data-view-set')===view)); }); }
  setView(root.dataset.view==='sheet' ? 'sheet' : 'vendor');
  function fallback(text){ return new Promise(function(done,fail){
    var area=document.createElement('textarea'); area.value=text; area.setAttribute('readonly','');
    area.style.position='fixed'; area.style.opacity='0'; document.body.appendChild(area); area.select();
    var ok=false; try{ ok=document.execCommand('copy'); }catch(e){} document.body.removeChild(area);
    if(ok) done(); else fail(); }); }
  function copy(text){ if(navigator.clipboard && window.isSecureContext){
    return navigator.clipboard.writeText(text).catch(function(){ return fallback(text); }); } return fallback(text); }
  function closeMenus(except){ document.querySelectorAll('details.menu[open]').forEach(function(m){ if(m!==except) m.removeAttribute('open'); }); }
  function show(id){ var tpl=document.getElementById(id); if(!tpl || !drawer) return;
    drawer.querySelector('.drawer-body').replaceChildren(tpl.content.cloneNode(true));
    if(!drawer.open) drawer.showModal(); drawer.scrollTop=0; }
  document.addEventListener('click',function(event){
    var target=event.target; if(!target.closest) return;
    closeMenus(target.closest('details.menu'));
    if(target===drawer || target.closest('[data-close]')){ drawer.close(); return; }
    var view=target.closest('[data-view-set]');
    if(view){ var v=view.getAttribute('data-view-set'); setView(v); try{localStorage.setItem('ink:parts-view',v)}catch(e){} return; }
    var item=target.closest('[role="menuitem"]'); if(item) closeMenus();
    // A link that also copies (an order pad) copies first and still opens.
    var copier=target.closest('[data-copy]');
    if(copier){ copy(copier.getAttribute('data-copy')).then(function(){ copier.setAttribute('data-copied','');
      setTimeout(function(){ copier.removeAttribute('data-copied'); },1400); },function(){}); return; }
    var download=target.closest('[data-download]');
    if(download){ var owner=download.closest('[data-csv]'); if(!owner) return;
      var url=URL.createObjectURL(new Blob([owner.getAttribute('data-csv')],{type:'text/csv'}));
      var link=document.createElement('a'); link.href=url; link.download=owner.getAttribute('data-filename')||'order.csv';
      document.body.appendChild(link); link.click(); link.remove(); setTimeout(function(){ URL.revokeObjectURL(url); },1000); return; }
    var detail=target.closest('[data-detail]');
    if(detail){ show(detail.getAttribute('data-detail')); return; }
    if(target.closest('[data-print]')) window.print();
  });
  document.addEventListener('keydown',function(event){ if(event.key==='Escape') closeMenus(); });
})();
