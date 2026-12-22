import os,sys,time,json,hmac,hashlib,struct,base64
from selenium import webdriver
from selenium.webdriver.firefox.options import Options
from selenium.webdriver.firefox.service import Service
from selenium.webdriver.common.by import By
os.environ['MOZ_HEADLESS']='1'
o=Options(); o.binary_location='/tmp/mm/root/envs/ff/bin/firefox'; o.add_argument('-headless')
d=webdriver.Firefox(options=o,service=Service('/tmp/mm/root/envs/ff/bin/geckodriver',log_output='/tmp/gecko.log')); d.set_window_size(1280,900)
fails=0
def ok(c,m):
    global fails; fails+=0 if c else 1; print(('PASS ' if c else 'FAIL ')+m)
def q(s): return d.find_element(By.CSS_SELECTOR,s)
def qa(s): return d.find_elements(By.CSS_SELECTOR,s)
def js(s,*a): return d.execute_script(s,*a)
def wait(fn,t=6):
    end=time.time()+t
    while time.time()<end:
        try:
            r=fn()
            if r: return r
        except Exception: pass
        time.sleep(0.1)
def typ(sel,val): e=q(sel); e.clear(); e.send_keys(val)
def totp(secret,off=0):
    key=base64.b32decode(secret+'='*((8-len(secret)%8)%8)); c=int(time.time()//30)+off
    h=hmac.new(key,struct.pack('>Q',c),hashlib.sha1).digest(); o=h[19]&15
    return '%06d'%((struct.unpack('>I',h[o:o+4])[0]&0x7fffffff)%1000000)
d.get('http://127.0.0.1:3000/'); wait(lambda:qa('#lf'))
js("window.__viol=[];document.addEventListener('securitypolicyviolation',e=>window.__viol.push(e.violatedDirective+' '+e.blockedURI));")
typ('#lu','admin'); typ('#lp','adminpass123'); js("document.querySelector('#lf').requestSubmit()")
ok(wait(lambda:len(qa('#nav button'))==13),'signed in (no 2FA yet)')
js("document.querySelector('[data-t=acct]').click()"); wait(lambda:qa('#ms'))
q('#ms').click(); wait(lambda:qa('#mk'))
secret=q('#mk').text.strip(); ok(len(secret)==32,'real Firefox shows the setup key: %s...'%secret[:6])
typ('#me1',totp(secret)); js("document.querySelector('#mef').requestSubmit()")
ok(wait(lambda:qa('#rcodes')),'2FA enabled; recovery codes displayed')
codes=q('#rcodes').text.split(); ok(len(codes)==10,'%d recovery codes'%len(codes))
q('#mdone').click(); ok(wait(lambda:'On' in q('#mfa').text),'Account shows two-factor On')
q('#out').click(); wait(lambda:qa('#lf'))
typ('#lu','admin'); typ('#lp','adminpass123'); js("document.querySelector('#lf').requestSubmit()")
ok(wait(lambda:qa('#of')) and not qa('#nav'),'password step now asks for the code; not signed in')
typ('#lo','000000'); js("document.querySelector('#of').requestSubmit()"); time.sleep(0.8)
ok(qa('#of') and not qa('#nav'),'wrong code: still on the code screen')
typ('#lo',totp(secret,+1)); js("document.querySelector('#of').requestSubmit()")
ok(wait(lambda:len(qa('#nav button'))==13),'authenticator code signs in')
q('#out').click(); wait(lambda:qa('#lf'))
typ('#lu','admin'); typ('#lp','adminpass123'); js("document.querySelector('#lf').requestSubmit()"); wait(lambda:qa('#of'))
typ('#lo',codes[0].lower()); js("document.querySelector('#of').requestSubmit()")
ok(wait(lambda:len(qa('#nav button'))==13),'a recovery code (typed lowercase) signs in')
q('#out').click(); wait(lambda:qa('#lf'))
typ('#lu','admin'); typ('#lp','adminpass123'); js("document.querySelector('#lf').requestSubmit()"); wait(lambda:qa('#of'))
typ('#lo',codes[0]); js("document.querySelector('#of').requestSubmit()"); time.sleep(0.8)
ok(qa('#of') and not qa('#nav'),'the same recovery code a second time is refused')
v=js("return window.__viol"); ok(len(v)==0,'no CSP violations through the whole 2FA journey'+('' if not v else ': %s'%v))
d.quit(); sys.exit(1 if fails else 0)
