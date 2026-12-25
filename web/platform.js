const loginPanel=document.getElementById('login');
const dashboard=document.getElementById('dashboard');
const message=document.getElementById('message');
const messageDash=document.getElementById('messageDash');
const logout=document.getElementById('logout');
let token=sessionStorage.getItem('platform_token')||'';
async function api(path,options={}) {
  const headers={'Content-Type':'application/json',...(options.headers||{})};
  if(token) headers.Authorization='Bearer '+token;
  const response=await fetch(path,{...options,headers});
  const body=await response.json().catch(()=>({}));
  if(!response.ok) throw new Error(body.error||('Request failed ('+response.status+')'));
  return body;
}
function showDashboard(){loginPanel.classList.add('hidden');dashboard.classList.remove('hidden');logout.classList.remove('hidden');loadBusinesses();loadAudit();}
function showLogin(){dashboard.classList.add('hidden');loginPanel.classList.remove('hidden');logout.classList.add('hidden');}
document.getElementById('loginForm').addEventListener('submit',async event=>{
  event.preventDefault();message.textContent='';
  try{
    const result=await api('/platform/login',{method:'POST',body:JSON.stringify({username:document.getElementById('username').value,password:document.getElementById('password').value})});
    token=result.token;sessionStorage.setItem('platform_token',token);document.getElementById('password').value='';showDashboard();
  }catch(error){message.textContent=error.message;}
});
async function loadBusinesses(){
  messageDash.textContent='Loading…';const body=document.getElementById('businessRows');body.replaceChildren();
  try{
    const rows=await api('/platform/businesses');
    for(const business of rows){
      const tr=document.createElement('tr');
      const name=document.createElement('td');name.textContent=business.name;
      const id=document.createElement('td');id.textContent=String(business.id);
      const status=document.createElement('td');status.textContent=business.status;status.className='status '+business.status;
      const created=document.createElement('td');created.textContent=business.created_at;
      const controls=document.createElement('td');const group=document.createElement('div');group.className='actions';
      for(const [label,value,kind] of [['Activate','active','secondary'],['Suspend','suspended','danger'],['Close','closed','danger']]){
        const button=document.createElement('button');button.textContent=label;button.className=kind;
        button.addEventListener('click',()=>changeStatus(business.id,value,button));group.append(button);
      }
      controls.append(group);tr.append(name,id,status,created,controls);body.append(tr);
    }
    messageDash.textContent=rows.length+' business(es)';
  }catch(error){messageDash.textContent=error.message;if(error.message.includes('session')){token='';sessionStorage.removeItem('platform_token');showLogin();}}
}
async function changeStatus(id,status,button){
  if(!confirm('Change business '+id+' status to '+status+'?'))return;
  button.disabled=true;messageDash.textContent='';
  try{await api('/platform/businesses/'+id+'/status',{method:'PATCH',body:JSON.stringify({status})});await loadBusinesses();await loadAudit();}
  catch(error){messageDash.textContent=error.message;}finally{button.disabled=false;}
}
async function loadAudit(){
  const body=document.getElementById('auditRows');const status=document.getElementById('auditMessage');body.replaceChildren();status.textContent='Loading…';
  try{
    const rows=await api('/platform/audit');
    for(const event of rows){
      const tr=document.createElement('tr');
      for(const value of [event.created_at,event.admin_username,event.action,event.target_type+(event.target_id==null?'':' #'+event.target_id),JSON.stringify(event.details)]){
        const td=document.createElement('td');td.textContent=value;tr.append(td);
      }
      body.append(tr);
    }
    status.textContent=rows.length+' event(s)';
  }catch(error){status.textContent=error.message;if(error.message.includes('session')){token='';sessionStorage.removeItem('platform_token');showLogin();}}
}
document.getElementById('refresh').addEventListener('click',()=>{loadBusinesses();loadAudit();});
document.getElementById('refreshAudit').addEventListener('click',loadAudit);
logout.addEventListener('click',async()=>{try{await api('/platform/logout',{method:'POST'});}catch(error){}token='';sessionStorage.removeItem('platform_token');showLogin();});
if(token)showDashboard();
