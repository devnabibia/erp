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
  const S=await session('c1','cashierpass1');const {w,d,$}=S;const errs=[];w.addEventListener('error',e=>errs.push(e.message));
  const toasts=()=>[...d.querySelectorAll('.toast')].map(t=>t.textContent);
  const stat=l=>[...d.querySelectorAll('.stat')].find(s=>s.textContent.startsWith(l))?.querySelector('b').textContent;
  ok([...d.querySelectorAll('#nav button')].map(b=>b.textContent).join()==='POS,Transactions,Shifts,Stock,Account','cashier tabs: POS, Transactions, Shifts, Stock, Account');
  ok($('#tillbar').textContent.includes('No till open'),'POS banner warns that no till is open');
  d.querySelector('[data-t=till]').click();await sleep(500);
  $('#t1').value='100';$('#tof').requestSubmit();await sleep(700);
  ok(stat('Expected in drawer')==='100.00'&&toasts().includes('Till opened'),'till opened with float 100.00 -> expected 100.00');
  d.querySelector('[data-t=pos]').click();await sleep(600);
  ok($('#tillbar').textContent.includes('Till open since'),'POS banner now says till is open');
  d.querySelector('.tile').click();d.querySelector('#chg').click();await sleep(800);
  d.querySelector('[data-t=till]').click();await sleep(600);
  ok(stat('Expected in drawer')==='101.50'&&stat('Cash sales')==='1.50'&&stat('Sales on this till')==='1','after a 1.50 cash sale: expected 101.50');
  $('#m2').value='0';$('#m3').value='x';$('#tmf').requestSubmit();await sleep(500);
  ok($('#m2').validity.valid===false&&stat('Expected in drawer')==='101.50','zero amount is blocked by the form itself (min 0.01); nothing recorded');
  $('#m1').value='out';$('#m2').value='5';$('#m3').value='<b>milk</b>';$('#tmf').requestSubmit();await sleep(700);
  ok(stat('Expected in drawer')==='96.50','paid out 5.00 -> expected 96.50');
  $('#c1t').value='96';$('#c2t').value='coin missing';$('#tcf').requestSubmit();await sleep(800);
  ok(d.querySelector('.card .total b.short')?.textContent==='Short by 0.50','Z card: "Short by 0.50"');
  ok(!!$('#tof'),'after closing, the Open-till form is back');
  ok(d.body.textContent.includes('Short by 0.50')&&[...d.querySelectorAll('table')].pop().textContent.includes('96.50'),'history lists expected 96.50 and the variance');
  d.querySelector('[data-t=pos]').click();await sleep(500);
  ok($('#tillbar').textContent.includes('No till open'),'POS banner back to "No till open"');
  console.log('   cashier JS errors:',errs.length?errs:'none');S.close();
  // manager
  const M=await session('mgr1','managerpass1');
  M.d.querySelector('[data-t=till]').click();await sleep(700);
  const rows=[...M.d.querySelectorAll('table')].pop();
  ok(rows.textContent.includes('c1')&&rows.textContent.includes('Short by 0.50'),'manager sees all sessions incl. cashier c1 and the variance');
  M.d.querySelector('[data-sd]').click();await sleep(600);
  const det=M.$('#sdet').textContent;
  ok(det.includes('<b>milk</b>')&&!M.$('#sdet b')?.textContent.includes('milk')&&det.includes('Note: coin missing')&&det.includes('Expected in drawer'),'details show escaped reason, note and totals');
  M.close();
})();
