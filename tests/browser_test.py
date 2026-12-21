import os,sys,time,json,glob,shutil,urllib.request
from selenium import webdriver
from selenium.webdriver.firefox.options import Options
from selenium.webdriver.firefox.service import Service
from selenium.webdriver.common.by import By
from selenium.common.exceptions import StaleElementReferenceException
os.environ['MOZ_HEADLESS']='1'
BASE='http://127.0.0.1:3000'; MODE=sys.argv[1] if len(sys.argv)>1 else 'full'
DL='/tmp/dl'; shutil.rmtree(DL,ignore_errors=True); os.makedirs(DL)
o=Options(); o.binary_location='/tmp/mm/root/envs/ff/bin/firefox'; o.add_argument('-headless')
o.set_preference('browser.download.folderList',2); o.set_preference('browser.download.dir',DL); o.set_preference('browser.download.useDownloadDir',True)
o.set_preference('browser.helperApps.neverAsk.saveToDisk','text/csv,application/octet-stream'); o.set_preference('browser.download.manager.showWhenStarting',False)
d=webdriver.Firefox(options=o,service=Service('/tmp/mm/root/envs/ff/bin/geckodriver',log_output='/tmp/gecko.log'))
d.set_window_size(1280,900)
fails=0
def ok(c,m):
    global fails; fails+=0 if c else 1; print(('PASS ' if c else 'FAIL ')+m)
def q(s): return d.find_element(By.CSS_SELECTOR,s)
def qa(s): return d.find_elements(By.CSS_SELECTOR,s)
def wait(fn,t=6):
    end=time.time()+t
    while time.time()<end:
        try:
            r=fn()
            if r: return r
        except Exception: pass
        time.sleep(0.1)
    return None
def js(s,*a): return d.execute_script(s,*a)
def tab(name): js("document.querySelector('[data-t=%s]').click()"%name)
def type_(sel,val):
    # the UI re-renders a tab after some actions; retry if we grabbed a field from the render that was just replaced
    for _ in range(8):
        try:
            e=q(sel); e.clear(); e.send_keys(val); return
        except StaleElementReferenceException:
            time.sleep(0.25)
    raise AssertionError('field %s kept going stale'%sel)
def api(path,body=None,tok=None,method=None):
    h={'content-type':'application/json'}; 
    if tok: h['Authorization']='Bearer '+tok
    r=urllib.request.Request(BASE+path,data=json.dumps(body).encode() if body is not None else None,headers=h,method=method)
    try: return json.load(urllib.request.urlopen(r))
    except urllib.error.HTTPError as e: return {'_status':e.code}

d.get(BASE+'/'); 
ok(wait(lambda:qa('#lf')),'real Firefox %s renders the login screen (inline script ran under the CSP)'%d.capabilities['browserVersion'])
js("window.__viol=[];document.addEventListener('securitypolicyviolation',e=>window.__viol.push(e.violatedDirective+' '+e.blockedURI));")

# --- is the CSP actually enforced? try to run an injected inline script
js("var s=document.createElement('script');s.textContent='window.__csp_bypass=1';document.head.appendChild(s);")
time.sleep(0.5)
bypass=js("return window.__csp_bypass===1"); viol=js("return window.__viol.length")
if MODE=='csp-off':
    ok(bypass and viol==0,'CSP_MODE=off: injected inline script RUNS and no violation is reported (test is sensitive)')
    d.quit(); sys.exit(0 if fails==0 else 1)
ok(not bypass,'CSP blocks an injected inline <script> (window.__csp_bypass stays undefined)')
ok(viol>=1,'browser reported the violation: %s'%js("return window.__viol[0]"))
js("window.__viol=[]")
js("var i=document.createElement('img');i.src='http://127.0.0.1:9/x.png';document.body.appendChild(i);")
time.sleep(0.3); ok(any('img-src' in v for v in js("return window.__viol")),'CSP blocks loading an external image (data exfiltration path)')
js("window.__viol=[]")

# --- login rate limit is visible to a real user
for i in range(6):
    type_('#lu','ghost'); type_('#lp','wrong-password-%d'%i); js("document.querySelector('#lf').requestSubmit()"); time.sleep(0.35)
ok(wait(lambda:any('too many failed' in t.text for t in qa('.toast'))),'after 6 wrong sign-ins the user sees "too many failed sign-in attempts"')

# --- sign in
type_('#lu','admin'); type_('#lp','adminpass123'); js("document.querySelector('#lf').requestSubmit()")
ok(wait(lambda:len(qa('#nav button'))==11),'admin signs in; 11 tabs: '+','.join(b.text for b in qa('#nav button')))

# --- POS with XSS payloads in product and customer names
ok(wait(lambda:len(qa('.tile'))>=3),'POS shows %d product tiles'%len(qa('.tile')))
ok(not qa('#grid img') and not qa('#grid script'),'hostile product names rendered as text: no <img>/<script> element exists')
ok(js("return window.__pwned===undefined"),'no injected handler ran in the POS (window.__pwned undefined)')
cola=[t for t in qa('.tile') if 'Cola' in t.text][0]; cola.click(); cola.click()
ok(wait(lambda:q('#tot').text=='3.00'),'two taps on Cola -> total 3.00')
js("var s=document.querySelector('#cust');s.value=s.options[1].value")
q('#chg').click()
ok(wait(lambda:'Sale #' in q('#rcpt').text),'charge works; receipt: '+q('#rcpt').text.replace('\n',' | ')[:70])
ok(not qa('#rcpt img') and js("return window.__pwned===undefined"),'customer name with <svg onload> shown as text on the receipt')

# --- stock + edit form
tab('stock'); ok(wait(lambda:'XSS' in q('#view').text),'Stock table lists the hostile SKUs as text')
ok(not qa('#view img') and not qa('#view svg') and js("return window.__pwned===undefined"),'no element injected in Stock, nothing executed')

# --- till (inline widths, forms)
tab('till'); wait(lambda:qa('#tof'))
type_('#t1','100'); js("document.querySelector('#tof').requestSubmit()")
ok(wait(lambda:'Expected in drawer' in q('#view').text),'till opens in the browser')
type_('#m2','5'); type_('#m3','tape'); js("document.querySelector('#tmf').requestSubmit()")
wait(lambda:'−5.00' in q('#view').text or '5.00' in q('#view').text)
type_('#c1t','95'); js("document.querySelector('#tcf').requestSubmit()")
ok(wait(lambda:'Till closed' in q('#view').text and 'Balanced' in q('#view').text or 'Over by' in q('#view').text or 'Short by' in q('#view').text),'till closes; result shown: '+(q('.total b').text if qa('.total b') else '?'))

# --- reports: inline style widths must work under style-src-attr, CSV download
tab('reports'); wait(lambda:qa('#rep .bar'))
widths=js("return [...document.querySelectorAll('.bar i')].map(e=>getComputedStyle(e).width)")
ok(widths and any(w!='0px' for w in widths),'report chart bars have real widths (inline style attributes allowed): %s'%widths[:3])
js("document.querySelector('#dls').click()")
f=wait(lambda:[x for x in glob.glob(DL+'/*.csv')],8)
ok(bool(f),'sales CSV downloaded by the real browser: %s'%(os.path.basename(f[0]) if f else None))
if f:
    b=open(f[0],'rb').read(); ok(b[:3]==b'\xef\xbb\xbf' and b'sale_id' in b,'CSV has the UTF-8 BOM and header; %d rows'%(b.decode('utf-8-sig').count('\n')-1))
    txt=b.decode('utf-8-sig'); ok('<svg' in txt and "'" not in txt.split('\n')[0],'hostile customer name present as plain text in the CSV')

# --- audit, users, contacts
tab('audit'); ok(wait(lambda:len(qa('#aut tr'))>3),'audit log lists %d rows in the browser'%len(qa('#aut tr')))
ok(not qa('#aut img') and 'login.failed' in q('#aut').text,'failed sign-ins (with ghost username) visible, as text')
tab('users'); wait(lambda:qa('#u1')); type_('#u1','browseruser'); type_('#u2','a-long-pass-1'); js("document.querySelector('#uf').requestSubmit()")
ok(wait(lambda:'browseruser' in q('#view').text),'admin creates a user from the Users form')
tab('users'); wait(lambda:qa('#u1')); type_('#u1','weakling'); type_('#u2','short'); 
ok(js("return document.querySelector('#u2').validity.valid===false"),'browser itself rejects a 5-character password (minlength 10)')

# --- CSP stayed quiet during all normal use
v=js("return window.__viol")
ok(len(v)==0,'no CSP violations during the whole session'+('' if not v else ': %s'%v))
ok(js("return window.__pwned===undefined"),'window.__pwned never set: no payload executed anywhere')
d.quit(); sys.exit(0 if fails==0 else 1)
