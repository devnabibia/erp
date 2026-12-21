const {JSDOM,VirtualConsole}=require('jsdom');const crypto=require('crypto');
const sleep=ms=>new Promise(r=>setTimeout(r,ms));const BASE='http://127.0.0.1:3000';const MODE=process.argv[2]||'main';
function b32(s){const A='ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';let bits=0,val=0;const out=[];for(const c of s.toUpperCase()){val=(val<<5)|A.indexOf(c);bits+=5;if(bits>=8){out.push((val>>>(bits-8))&255);bits-=8}}return Buffer.from(out)}
function totp(secret,off=0){const step=Math.floor(Date.now()/30000)+off;const b=Buffer.alloc(8);b.writeBigUInt64BE(BigInt(step));const h=crypto.createHmac('sha1',b32(secret)).update(b).digest();const o=h[19]&15;return String(((h.readUInt32BE(o)&0x7fffffff)%1000000)).padStart(6,'0')}
async function api(path,body,tok,ip){const h={'content-type':'application/json'};if(tok)h.Authorization='Bearer '+tok;if(ip)h['X-Real-IP']=ip;const r=await fetch(BASE+path,{method:body===undefined?'GET':'POST',headers:h,body:body===undefined?undefined:JSON.stringify(body)});return r.json()}
async function session(){
  const html=await (await fetch(BASE+'/')).text();
  const dom=new JSDOM(html,{runScripts:'dangerously',url:BASE+'/',virtualConsole:new VirtualConsole(),beforeParse(w){w.fetch=(u,o)=>fetch(new URL(u,BASE),o)}});
  return {w:dom.window,d:dom.window.document,$:s=>dom.window.document.querySelector(s),close:()=>dom.window.close()};
}
const ok=(c,m)=>console.log((c?'PASS ':'FAIL ')+m);
(async()=>{
  const S=await session();const {d,$,w}=S;const errs=[];w.addEventListener('error',e=>errs.push(e.message));
  const toasts=()=>[...d.querySelectorAll('.toast')].map(t=>t.textContent);
  const signin=async(u,p)=>{$('#lu').value=u;$('#lp').value=p;$('#lf').requestSubmit();await sleep(900)};
  if(MODE==='main'){
    // cash1 already has 2FA (set up through the API) so the Users tab has something to reset
    const adm=(await api('/login',{username:'admin',password:'adminpass123'},null,'10.5.0.1')).token;
    await api('/users',{username:'cash1',password:'cashierpass1',role:'cashier'},adm);
    const ct=(await api('/login',{username:'cash1',password:'cashierpass1'},null,'10.5.0.2')).token;
    const cs=(await api('/me/mfa/setup',{},ct)).secret;await api('/me/mfa/enable',{code:totp(cs)},ct);

    await signin('admin','adminpass123');
    ok($('#nav'),'signed in as admin (no 2FA yet)');
    d.querySelector('[data-t=acct]').click();await sleep(600);
    ok($('#ms')&&d.body.textContent.includes('Adds a code from your phone'),'Account tab offers "Set up two-factor"');
    $('#ms').click();await sleep(600);
    const secret=$('#mk').textContent;
    ok(/^[A-Z2-7]{32}$/.test(secret)&&d.body.textContent.includes('otpauth://totp/ERP:admin'),'setup shows a 32-character key and the otpauth link for "admin"');
    $('#me1').value='123456';$('#mef').requestSubmit();await sleep(600);
    ok(toasts().some(t=>t.includes('not right')),'a wrong code is rejected with a clear message');
    $('#me1').value=totp(secret);$('#mef').requestSubmit();await sleep(800);
    const codes=$('#rcodes').textContent.trim().split('\n');
    ok(codes.length===10&&codes.every(c=>/^[A-Z2-7]{5}-[A-Z2-7]{5}$/.test(c))&&d.body.textContent.includes('not shown again'),'10 recovery codes are shown once, with a warning');
    $('#mdone').click();await sleep(600);
    ok(d.querySelector('#mfa .bal')?.textContent.startsWith('On'),'Account now says two-factor is On');

    $('#out').click();await sleep(500);
    await signin('admin','adminpass123');
    ok($('#of')&&!$('#nav'),'sign-in with the password now asks for a two-factor code (and is not signed in yet)');
    $('#lo').value='000000';$('#of').requestSubmit();await sleep(800);
    ok($('#of')&&!$('#nav')&&toasts().length>0,'a wrong code keeps you on the code screen');
    $('#ob').click();await sleep(200);ok($('#lf'),'Back returns to the password form');
    await signin('admin','adminpass123');
    $('#lo').value=totp(secret,+1);$('#of').requestSubmit();await sleep(1000);
    ok($('#nav')&&d.querySelectorAll('#nav button').length===11,'the right code signs in; all 11 tabs');

    d.querySelector('[data-t=users]').click();await sleep(700);
    const crow=[...d.querySelectorAll('#view table tr')].find(r=>r.textContent.includes('cash1'));
    ok(crow.textContent.includes('on')&&crow.querySelector('[data-mr]'),'Users tab shows cash1 has 2FA on, with a Reset button');
    const arow=[...d.querySelectorAll('#view table tr')].find(r=>r.children[0]?.textContent==='admin');
    ok(!arow.querySelector('[data-mr]'),'your own row has no Reset button');
    crow.querySelector('[data-mr]').click();await sleep(800);
    const crow2=[...d.querySelectorAll('#view table tr')].find(r=>r.textContent.includes('cash1'));
    ok(crow2.children[3].textContent==='off'&&toasts().some(t=>t.includes('Two-factor reset')),"admin resets cash1's 2FA; row shows off");

    d.querySelector('[data-t=acct]').click();await sleep(600);
    $('#md1').value='adminpass123';$('#md2').value=codes[0].toLowerCase();$('#mdf').requestSubmit();await sleep(900);
    ok(toasts().includes('Two-factor turned off')&&$('#ms'),'turn off with password + a recovery code (typed in lowercase); setup is offered again');
    console.log('   JS errors:',errs.length?errs:'none');
  }else{ // REQUIRE_MFA=admin
    await signin('admin','adminpass123');
    ok($('#mfa')&&d.body.textContent.includes('Required for your role'),'admin is taken straight to the Account tab: "Required for your role"');
    ok(toasts().some(t=>t.includes('requires two-factor')),'with an explanation toast');
    d.querySelector('[data-t=pos]').click();await sleep(800);
    ok($('#mfa')&&!$('#grid'),'trying to open POS is refused and keeps them on the Account tab');
    $('#ms').click();await sleep(600);const secret=$('#mk').textContent;
    $('#me1').value=totp(secret);$('#mef').requestSubmit();await sleep(800);$('#mdone').click();await sleep(500);
    d.querySelector('[data-t=pos]').click();await sleep(800);
    ok($('#grid'),'after enrolling, POS opens on the same session');
    console.log('   JS errors:',errs.length?errs:'none');
  }
  S.close();
})();
