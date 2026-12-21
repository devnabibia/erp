const {JSDOM}=require('jsdom');const sleep=ms=>new Promise(r=>setTimeout(r,ms));
(async()=>{
  const html=await (await fetch('http://127.0.0.1:3000/')).text();
  const dom=new JSDOM(html,{runScripts:'dangerously',url:'http://127.0.0.1:3000/',beforeParse(w){w.fetch=(u,o)=>fetch(new URL(u,'http://127.0.0.1:3000'),o)}});
  const w=dom.window,d=w.document,$=s=>d.querySelector(s);const errs=[];w.addEventListener('error',e=>errs.push(e.message));
  const ok=(c,m)=>console.log((c?'PASS ':'FAIL ')+m);const toasts=()=>[...d.querySelectorAll('.toast')].map(t=>t.textContent);
  const sec=k=>$('#c-'+k);
  $('#lu').value='admin';$('#lp').value='adminpass123';$('#lf').requestSubmit();await sleep(800);
  d.querySelector('[data-t=contacts]').click();await sleep(600);
  let f=sec('customers').querySelector('.cf');
  f.querySelector('.f1').value='<b>Amina</b>';f.querySelector('.f2').value='amina@shop.com';f.querySelector('.f3').value='0700 111';f.requestSubmit();await sleep(700);
  ok(sec('customers').querySelector('tbody').textContent.includes('<b>Amina</b>')&&!sec('customers').querySelector('tbody b'),'customer added; name shown escaped');
  f=sec('suppliers').querySelector('.cf');f.querySelector('.f1').value='Fresh Wholesale';f.requestSubmit();await sleep(700);
  ok(sec('suppliers').querySelector('tbody').textContent.includes('Fresh Wholesale'),'supplier added');
  // edit: clear email
  sec('customers').querySelector('[data-e]').click();f=sec('customers').querySelector('.cf');
  ok(f.querySelector('.f1').value==='<b>Amina</b>'&&f.querySelector('.f2').value==='amina@shop.com','Edit prefills the form');
  f.querySelector('.f2').value='';f.requestSubmit();await sleep(700);
  ok(!sec('customers').querySelector('tbody').textContent.includes('amina@shop.com'),'blank email clears it');
  // bad email rejected by server
  sec('customers').querySelector('[data-e]').click();f=sec('customers').querySelector('.cf');
  f.querySelector('.f2').value='nope';f.querySelector('.f2').type='text';f.requestSubmit();await sleep(500);
  ok(toasts().includes('email looks invalid'),'server rejects a bad email, shown as error');
  // search
  let q=sec('suppliers').querySelector('.q');q.value='zzz';q.dispatchEvent(new w.Event('input'));
  ok(sec('suppliers').querySelector('tbody').textContent.includes('None'),'search with no match shows None');
  // POS: pick customer, sell, receipt shows name, history shows sale
  d.querySelector('[data-t=pos]').click();await sleep(600);
  ok($('#cust').options.length===2,'POS has customer picker (Walk-in + 1)');
  $('#cust').value=$('#cust').options[1].value;
  d.querySelector('.tile').click();d.querySelector('#chg').click();await sleep(800);
  ok($('#rcpt').textContent.includes('<b>Amina</b>'),'receipt names the customer');
  d.querySelector('[data-t=contacts]').click();await sleep(600);
  sec('customers').querySelector('[data-h]').click();await sleep(600);
  ok(sec('customers').querySelector('.hist').textContent.includes('Sale #1')&&sec('customers').querySelector('.hist').textContent.includes('1.50'),'Purchases shows the sale: '+sec('customers').querySelector('.hist').textContent.replace(/\s+/g,' ').slice(0,60));
  console.log('JS errors:',errs.length?errs:'none');w.close();
})();
