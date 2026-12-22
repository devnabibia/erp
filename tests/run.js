const {JSDOM}=require('jsdom');
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
(async()=>{
  const html=await (await fetch('http://127.0.0.1:3000/')).text();
  const dom=new JSDOM(html,{runScripts:'dangerously',url:'http://127.0.0.1:3000/',pretendToBeVisual:true,
    beforeParse(w){w.fetch=(u,o)=>fetch(new URL(u,'http://127.0.0.1:3000'),o);}});
  const w=dom.window,d=w.document,$=s=>d.querySelector(s);
  const errs=[];w.addEventListener('error',e=>errs.push(e.message));
  const ok=(c,m)=>console.log((c?'PASS ':'FAIL ')+m);
  const toasts=()=>[...d.querySelectorAll('.toast')].map(t=>t.textContent);
  const click=s=>$(s).click();
  ok($('#lf'),'login form shown');
  $('#lu').value='admin';$('#lp').value='adminpass123';$('#lf').requestSubmit();await sleep(800);
  ok($('#nav')&&$('#nav').children.length===13,'admin nav has 13 tabs');
  ok(d.querySelectorAll('.tile').length===1,'POS shows product tile');
  ok(!$('#grid').innerHTML.includes('<b>330'),'product name HTML-escaped (no injected <b>)');
  click('.tile');click('.tile');await sleep(50);
  ok($('#tot').textContent==='3.00','cart total 3.00 after 2 taps');
  $('#disc').value='0.50';$('#disc').dispatchEvent(new w.Event('input'));
  ok($('#tot').textContent==='2.50','discount applied -> 2.50');
  click('#chg');await sleep(800);
  ok($('#rcpt').textContent.includes('Sale #1')&&$('#rcpt').textContent.includes('Total 2.50'),'receipt shown: '+$('#rcpt').textContent.slice(0,60));
  ok($('.tile small').textContent.startsWith('8 '),'stock refreshed to 8');
  d.querySelector('[data-t=tx]').click();await sleep(500);
  ok($('#txrows').textContent.includes('#1'),'transactions screen lists completed sale');
  d.querySelector('[data-tx="1"]').click();await sleep(300);
  ok($('#txdetail').textContent.includes('Receipt #1'),'transaction receipt details open');
  // over-sell guard in UI
  d.querySelector('[data-t=pos]').click();await sleep(500);
  for(let i=0;i<9;i++)click('.tile');
  ok(toasts().some(t=>t.includes('Not enough stock')),'UI blocks adding beyond stock');
  // returns tab
  d.querySelector('[data-t=ret]').click();await sleep(500);
  d.querySelector('[data-s]').click();await sleep(500);
  $('[data-p]').value='1';$('#rform').requestSubmit();await sleep(600);
  ok(toasts().some(t=>t.startsWith('Refund')),'return processed: '+toasts().filter(t=>t.startsWith('Refund')));
  // purchasing
  d.querySelector('[data-t=buy]').click();await sleep(600);
  $('#o3').value='5';$('#o4').value='0.90';click('#oadd');click('#osave');await sleep(600);
  ok(d.querySelectorAll('[data-r]').length===1,'PO created and listed');
  d.querySelector('[data-r]').click();await sleep(600);
  d.querySelector('[data-t=stock]').click();await sleep(500);
  ok(d.querySelector('#view table').textContent.includes('14'),'stock 8+1 return+5 received = 14');
  d.querySelector('[data-t=dash]').click();await sleep(500);
  ok(d.querySelector('.stats').textContent.includes('Net revenue today'),'dashboard renders');
  console.log('JS errors:',errs.length?errs:'none');
  w.close();
})();
