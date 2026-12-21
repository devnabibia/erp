const {JSDOM,VirtualConsole}=require('jsdom');const sleep=ms=>new Promise(r=>setTimeout(r,ms));
const BASE='http://127.0.0.1:3000';
async function session(user,pw){
  const html=await (await fetch(BASE+'/')).text();
  const dom=new JSDOM(html,{runScripts:'dangerously',url:BASE+'/',virtualConsole:new VirtualConsole(),beforeParse(w){w.fetch=(u,o)=>fetch(new URL(u,BASE),o)}});
  const d=dom.window.document;d.querySelector('#lu').value=user;d.querySelector('#lp').value=pw;d.querySelector('#lf').requestSubmit();await sleep(800);
  return {w:dom.window,d,$:s=>d.querySelector(s),close:()=>dom.window.close()};
}
(async()=>{
  const ok=(c,m)=>console.log((c?'PASS ':'FAIL ')+m);
  const A=await session('admin','adminpass123');const errs=[];A.w.addEventListener('error',e=>errs.push(e.message));
  const {d,$,w}=A;const toasts=()=>[...d.querySelectorAll('.toast')].map(t=>t.textContent);
  ok([...d.querySelectorAll('#nav button')].map(b=>b.textContent).includes('Audit'),'admin sees the Audit tab');
  d.querySelector('[data-t=audit]').click();await sleep(700);
  ok(d.querySelectorAll('#aut tr').length===50&&!$('#aum').hidden,'first page shows 50 rows and a "Load more" button');
  $('#aum').click();await sleep(700);
  ok(d.querySelectorAll('#aut tr').length>50&&$('#aum').hidden,'Load more appends the rest (now '+d.querySelectorAll('#aut tr').length+' rows) and hides itself');
  $('#au3').value='login.failed';$('#au5').click();await sleep(700);
  const rows=[...d.querySelectorAll('#aut tr')];
  ok(rows.length===50&&rows.every(r=>r.children[2].textContent==='login.failed')&&!$('#aum').hidden,'filter action=login.failed -> first 50, all failed logins, Load more shown');
  $('#aum').click();await sleep(700);
  ok(d.querySelectorAll('#aut tr').length===56&&$('#aum').hidden,'Load more -> all 56 failed logins, button hides');
  ok($('#aut').textContent.includes('<img src=x onerror=alert(1)>')&&!$('#aut img'),'attacker-supplied username displayed as text, no element injected');
  $('#au3').value='';$('#au4').value='mgr1';$('#au5').click();await sleep(700);
  ok([...d.querySelectorAll('#aut tr')].every(r=>r.children[1].textContent==='mgr1')&&d.querySelectorAll('#aut tr').length>0,'filter by username mgr1');
  $('#au4').value='nobody';$('#au5').click();await sleep(600);
  ok($('#aut').textContent.includes('No entries'),'no match shows "No entries"');
  $('#au4').value='';$('#au3').value='product.update';$('#au5').click();await sleep(600);
  ok($('#aut').textContent.includes('price_cents: {"from":150,"to":175}'),'product.update shows old -> new price: '+$('#aut tr td:last-child').textContent.slice(0,70));
  console.log('   admin JS errors:',errs.length?errs:'none');A.close();
  // manager: no Audit tab, can force-close cash1's open till
  const M=await session('mgr1','managerpass1');
  ok(![...M.d.querySelectorAll('#nav button')].map(b=>b.textContent).includes('Audit'),'manager does not see the Audit tab');
  M.d.querySelector('[data-t=till]').click();await sleep(700);
  const fc=M.d.querySelector('[data-fc]');ok(!!fc,'manager sees "Force close" on the cashier\'s open till');
  fc.click();M.$('#fc1').value='100';M.$('#fc2').value='<b>left early</b>';M.$('#fcf').requestSubmit();await sleep(900);
  ok(M.d.querySelector('.total b.short')?.textContent==='Short by 1.50','force-close shows "Short by 1.50" (expected 101.50, counted 100.00)');
  ok(!M.d.querySelector('[data-fc]'),'Force close button gone once closed');
  M.d.querySelector('[data-sd]').click();await sleep(700);
  const det=M.$('#sdet').textContent;
  ok(det.includes('Closed by mgr1')&&det.includes('Force-closed by mgr1')&&det.includes('<b>left early</b>')&&!M.$('#sdet b')?.textContent.includes('left early'),'details: closed by mgr1, note shows the reason (escaped)');
  M.close();
  // admin sees it in the audit log
  const A2=await session('admin','adminpass123');A2.d.querySelector('[data-t=audit]').click();await sleep(600);
  A2.$('#au3').value='till.force_close';A2.$('#au5').click();await sleep(600);
  ok(A2.$('#aut').textContent.includes('left early')&&A2.$('#aut').textContent.includes('variance_cents: -150'),'audit log shows the force-close with reason and variance -150');
  A2.close();
})();
