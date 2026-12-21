import sys,json,time,hmac,hashlib,struct,base64,random,subprocess,urllib.request,urllib.error,threading
BASE='http://127.0.0.1:3000'; SECTION=sys.argv[1]
def psql(q): return subprocess.run(['su','postgres','-c',f'psql -d erp -qAtc "{q}"'],capture_output=True,text=True).stdout.strip()
def call(method,path,body=None,tok=None,ip=None):
    h={'content-type':'application/json'}
    if tok: h['Authorization']='Bearer '+tok
    if ip: h['X-Real-IP']=ip
    r=urllib.request.Request(BASE+path,data=json.dumps(body).encode() if body is not None else None,headers=h,method=method)
    try:
        resp=urllib.request.urlopen(r); return resp.status,json.load(resp)
    except urllib.error.HTTPError as e:
        try: return e.code,json.loads(e.read())
        except Exception: return e.code,{}
def totp(secret,off=0,t=None):
    key=base64.b32decode(secret+'='*((8-len(secret)%8)%8)); c=int((t or time.time())//30)+off
    h=hmac.new(key,struct.pack('>Q',c),hashlib.sha1).digest(); o=h[19]&15
    return '%06d'%((struct.unpack('>I',h[o:o+4])[0]&0x7fffffff)%1000000)
fails=0
def ok(c,m):
    global fails; fails+=0 if c else 1; print(('PASS ' if c else 'FAIL ')+m)
ipn=[0]
def fresh_ip(): ipn[0]+=1; return '10.7.%d.%d'%(ipn[0]//250,ipn[0]%250+1)
def login(u,p,otp=None,ip=None):
    b={'username':u,'password':p}; 
    if otp is not None: b['otp']=otp
    return call('POST','/login',b,ip=ip or fresh_ip())
def tokof(u,p): s,j=login(u,p); return j['token']
def mkuser(adm,u,p,role): return call('POST','/users',{'username':u,'password':p,'role':role},adm)

AP='adminpass123'
if SECTION=='main':
    adm=tokof('admin',AP)
    mkuser(adm,'cash1','cashierpass1','cashier'); mkuser(adm,'mgr1','managerpass1','manager')
    s,j=login('admin',AP); ok(s==200 and 'token' in j and j.get('mfa_setup_required') is False,'no 2FA yet: normal login, mfa_setup_required=false')
    s,me=call('GET','/me',tok=adm); ok(me['mfa_enabled'] is False,'/me says mfa_enabled=false')
    s,su=call('POST','/me/mfa/setup',tok=adm); sec=su['secret']
    ok(s==200 and len(sec)==32 and sec.isalnum() and 'issuer=ERP' in su['otpauth_uri'] and sec in su['otpauth_uri'],'setup returns a 160-bit base32 secret and an otpauth:// URI')
    ok(call('POST','/login',{'username':'admin','password':AP},ip=fresh_ip())[1].get('mfa_required') is None,'a pending (unconfirmed) secret does not turn 2FA on')
    wrong='000000' if totp(sec)!='000000' else '111111'
    s,j=call('POST','/me/mfa/enable',{'code':wrong},adm); ok(s==400,'enable with a wrong code -> 400')
    s,j=call('POST','/me/mfa/enable',{'code':totp(sec)},adm); codes=j.get('recovery_codes',[]); e_step=int(time.time()//30)
    ok(s==200 and len(codes)==10 and all(len(c)==11 and c[5]=='-' for c in codes) and len(set(codes))==10,'enable with the right code -> 10 distinct recovery codes (XXXXX-XXXXX)')
    ok(call('POST','/me/mfa/enable',{'code':totp(sec)},adm)[0]==409 and call('POST','/me/mfa/setup',tok=adm)[0]==409,'enable/setup again while on -> 409')
    ok(call('GET','/me',tok=adm)[1]['mfa_enabled'] is True,'/me says mfa_enabled=true')
    users_json=json.dumps(call('GET','/users',tok=adm)[1]); me_json=json.dumps(call('GET','/me',tok=adm)[1])
    ok('"mfa_enabled": true' in users_json and 'secret' not in users_json and 'secret' not in me_json and sec not in users_json+me_json,'the secret is never returned by /users or /me')
    plain=codes[0].replace('-','')
    ok(psql("select count(*) from mfa_recovery_codes where code_hash like '%"+plain[:5]+"%'")=='0' and psql("select count(*) from mfa_recovery_codes")=='10','recovery codes are stored hashed (plaintext not found), 10 rows')

    print('-- login with 2FA')
    before=psql('select count(*) from sessions')
    s,j=login('admin',AP); ok(s==200 and j=={'mfa_required':True},'password only -> {"mfa_required": true}, no token')
    ok(psql('select count(*) from sessions')==before,'no session was created by the password-only step')
    ok(psql("select count(*) from audit_log where action='login.failed' and details->>'reason'='wrong one-time code'")=='0','asking for the code is not counted as a failure')
    s,j=login('admin',AP,wrong); ok(s==401,'wrong code -> 401')
    ok(psql("select count(*) from audit_log where action='login.failed' and details->>'reason'='wrong one-time code'")=='1','...and audited as "wrong one-time code"')
    ok(login('admin',AP,totp(sec,0))[0]==401,'the code that enabled 2FA cannot be reused to sign in (its step is spent)')
    s,j=login('admin',AP,totp(sec,+1)); ok(s==200 and 'token' in j,'the next 30-second code signs in (also shows the drift allowance)')
    ok(psql("select count(*) from audit_log where action='login' and details->>'mfa'='true'")=='1','audit records mfa:true on that sign-in')
    ok(login('admin',AP,totp(sec,+1))[0]==401,'the same code cannot be used twice (replay refused)')
    ok(login('admin',AP,totp(sec,0))[0]==401,'an older code than the last accepted one is refused')
    ok(login('admin',AP,totp(sec,+3))[0]==401,'a code 90 seconds ahead is refused')
    ok(login('admin',AP,totp(sec,-2))[0]==401,'a code 60 seconds behind is refused')

    print('-- recovery codes')
    rc=codes[1]; s,j=login('admin',AP,rc.lower().replace('-',' ')); ok(s==200,'recovery code works (typed lowercase with a space)')
    ok(login('admin',AP,rc)[0]==401,'a recovery code works only once')
    ok(login('admin',AP,'ZZZZZ-ZZZZZ')[0]==401,'a made-up recovery code is refused')
    ok(psql("select count(*) from mfa_recovery_codes where used_at is not null")=='1','exactly one recovery code is marked used')

    print('-- one code, six simultaneous sign-ins (waiting for the clock to reach a fresh 30 s step, up to 30 s)')
    last=int(psql("select totp_last_step from users where username='admin'"))
    while int(time.time()//30)+1<=last: time.sleep(1)
    code=totp(sec,+1)
    res=[]
    def go(): res.append(login('admin',AP,code,fresh_ip())[0])
    th=[threading.Thread(target=go) for _ in range(6)]; [t.start() for t in th]; [t.join() for t in th]
    ok(sorted(res).count(200)==1 and sorted(res).count(401)==5,'6 parallel sign-ins with one valid code: exactly one wins (%s)'%sorted(res))

    print('-- guessing the code is rate limited like guessing the password')
    same='203.0.113.99'
    r=[login('admin',AP,'%06d'%random.randrange(10**6),same)[0] for _ in range(6)]
    ok(r[:5]==[401]*5 and r[5]==429,'5 wrong codes then 429 for that address+username: %s'%r)
    ok(login('admin',AP,codes[5],same)[0]==429,'even a valid recovery code is refused while blocked (and is not consumed)')
    time.sleep(4)
    ok(psql("select count(*) from mfa_recovery_codes where used_at is not null")=='1','the refused recovery code was not consumed')

    print('-- turning 2FA off (using recovery codes, so no waiting)')
    s,j=login('admin',AP,codes[3]); adm=j['token']
    s,_=call('POST','/me/mfa/disable',{'password':'wrongpassword1','code':codes[4]},adm); ok(s==400,'disable with the wrong password -> 400')
    s,_=call('POST','/me/mfa/disable',{'password':AP,'code':'123456'},adm); ok(s==400,'disable with the right password but a wrong code -> 400')
    ok(psql("select count(*) from audit_log where action='mfa.disable_failed'")=='2','both failures are audited (mfa.disable_failed x2)')
    ok(psql("select count(*) from mfa_recovery_codes where used_at is not null")=='2','a recovery code offered with the WRONG password was not consumed')
    ok(call('GET','/me',tok=adm)[1]['mfa_enabled'] is True,'still on after the failed attempts: a stolen session alone cannot turn it off')
    s,_=call('POST','/me/mfa/disable',{'password':AP,'code':codes[4]},adm); ok(s==200,'disable with password + a valid recovery code -> 200')
    ok(psql("select totp_enabled::text||'/'||coalesce(totp_secret,'null')||'/'||totp_last_step from users where username='admin'")=='false/null/0','secret erased, enabled=false')
    ok(psql("select count(*) from mfa_recovery_codes where user_id=1")=='0','recovery codes deleted')
    s,j=login('admin',AP); ok(s==200 and 'token' in j,'password-only login works again')
    ok(call('POST','/me/mfa/disable',{'password':AP,'code':'123456'},j['token'])[0]==409,'disable when it is not on -> 409')
    ok(psql("select string_agg(action,',' order by id) from audit_log where action like 'mfa.%'")=='mfa.enable,mfa.disable_failed,mfa.disable_failed,mfa.disable','audit trail: enable, 2 failed disables, disable')

    print("-- admin resets someone else's 2FA (lost phone)")
    cash=tokof('cash1','cashierpass1'); adm=tokof('admin',AP)
    s,su=call('POST','/me/mfa/setup',tok=cash); call('POST','/me/mfa/enable',{'code':totp(su['secret'])},cash)
    ok(login('cash1','cashierpass1')[1]=={'mfa_required':True},'cash1 now needs a code')
    mgr=tokof('mgr1','managerpass1'); cid=[u['id'] for u in call('GET','/users',tok=adm)[1] if u['username']=='cash1'][0]
    ok(call('POST','/users/%d/mfa/reset'%cid,tok=mgr)[0]==403,"a manager cannot reset another user's 2FA (403)")
    ok(call('POST','/users/9999/mfa/reset',tok=adm)[0]==404,'unknown user -> 404')
    s,_=call('POST','/users/%d/mfa/reset'%cid,tok=adm); ok(s==200,"admin resets cash1's 2FA")
    ok(call('GET','/me',tok=cash)[0]==401,"cash1's existing sessions were ended")
    s,j=login('cash1','cashierpass1'); ok(s==200 and 'token' in j,'cash1 signs in with just a password and can enrol again')
    ok(psql("select count(*) from audit_log where action='mfa.reset'")=='1','mfa.reset audited')
    ok(psql("select totp_secret is null from users where username='cash1'")=='t','secret removed by the reset')

elif SECTION=='enforce':
    adm=tokof('admin',AP)  # REQUIRE_MFA=admin,manager
    s,j=login('admin',AP); ok(j.get('mfa_setup_required') is True,'login says mfa_setup_required=true for an admin when REQUIRE_MFA covers admins'); adm=j['token']
    s,j=call('GET','/products',tok=adm); ok(s==403 and j.get('mfa_setup_required') is True,'admin without 2FA is blocked from normal routes (403 mfa_setup_required)')
    ok(call('GET','/users',tok=adm)[0]==403 and call('GET','/audit',tok=adm)[0]==403,'...including /users and /audit')
    ok(call('GET','/me',tok=adm)[0]==200,'...but /me is allowed')
    s,su=call('POST','/me/mfa/setup',tok=adm); sec=su['secret']
    s,j=call('POST','/me/mfa/enable',{'code':totp(sec)},adm); ok(s==200,'enrol (setup + enable) is allowed while blocked')
    ok(call('GET','/products',tok=adm)[0]==200 and call('GET','/users',tok=adm)[0]==200,'after enrolling, normal routes work on the same session')
    # a manager and a cashier
    mk=mkuser(adm,'mgr1','managerpass1','manager'); mkuser(adm,'cash1','cashierpass1','cashier')
    s,j=login('mgr1','managerpass1'); mt=j['token']; ok(j.get('mfa_setup_required') is True and call('GET','/reports/summary',tok=mt)[0]==403,'manager must enrol too: blocked until then')
    s,j=login('cash1','cashierpass1'); ct=j['token']; ok(j.get('mfa_setup_required') is False and call('GET','/products',tok=ct)[0]==200,'cashier is not affected (role not in REQUIRE_MFA)')
    ok(call('POST','/logout',tok=mt)[0]==200,'a blocked user can still sign out')
    s,j=call('POST','/me/mfa/disable',{'password':AP,'code':totp(sec,+1)},adm); ok(s==200 and call('GET','/products',tok=adm)[0]==403,'turning 2FA off again puts the admin back in "must enrol" state')

elif SECTION=='idle':
    s,j=login('admin',AP); tok=j['token']  # IDLE_TIMEOUT_SECS=4
    ok(call('GET','/me',tok=tok)[0]==200,'fresh session works')
    for i in range(4):
        time.sleep(2); s,_=call('GET','/me',tok=tok)
    ok(s==200,'activity every 2 s keeps a 4-second-idle-limit session alive for 8+ s (it is sliding, not absolute)')
    time.sleep(5.5); ok(call('GET','/me',tok=tok)[0]==401,'5.5 s with no requests -> session is gone (401)')
    s,j=login('admin',AP); ok(s==200,'signing in again works')
    n1=psql("select count(*) from sessions"); print('   sessions rows now:',n1)
print('FAILS:',fails); sys.exit(1 if fails else 0)
