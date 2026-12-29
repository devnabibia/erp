import { useEffect, useState, FormEvent } from "react";
import { api, fail } from "./api";

type Staff = { id: number; username: string; role: string; disabled: boolean };
type Entry = { at: string; user: string; approver: string | null; action: string; detail: string };

export function StaffList() {
  const [list, setList] = useState<Staff[]>([]);
  const load = () => api<Staff[]>("staff").then(setList).catch(fail);
  useEffect(() => { load(); }, []);
  const [target, setTarget] = useState<Staff | null>(null);
  const reset = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const password = new FormData(e.currentTarget).get("password");
    api("password", { user_id: target!.id, password }).then(() => { alert("Password reset"); setTarget(null); }).catch(fail);
  };
  return (
    <>
      <h2>Staff</h2>
      <button onClick={load}>Refresh list</button>
      {target && <form onSubmit={reset}><input name="password" type="password" minLength={8} placeholder={`New password for ${target.username}`} required /><button>Save password</button></form>}
      <table><tbody>{list.map(s => <tr key={s.id}><td>{s.username}</td><td>{s.role}</td><td>{s.disabled ? "Disabled" : "Active"}</td>
        <td><button onClick={() => setTarget(s)}>Reset password</button>{" "}
          <button onClick={() => api("staff/disable", { user_id: s.id, disabled: !s.disabled }).then(load).catch(fail)}>{s.disabled ? "Enable" : "Disable"}</button></td></tr>)}</tbody></table>
    </>
  );
}

export function Account() {
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const v = Object.fromEntries(new FormData(e.currentTarget));
    api("password", v).then(() => { alert("Password changed. Sign in again."); location.reload(); }).catch(fail);
  };
  return (
    <>
      <h2>Change your password</h2>
      <form onSubmit={submit}>
        <input name="current" type="password" placeholder="Current password" required />
        <input name="password" type="password" minLength={8} placeholder="New password" required />
        <button>Change password</button>
      </form>
    </>
  );
}

export function Activity() {
  const [list, setList] = useState<Entry[]>([]);
  const load = () => api<Entry[]>("activity").then(setList).catch(fail);
  useEffect(() => { load(); }, []);
  return (
    <>
      <h1>Activity log</h1>
      <button onClick={() => api<{ path: string }>("backup", {}).then(r => { alert(`Saved ${r.path}`); load(); }).catch(fail)}>Back up now</button>
      <table><thead><tr><th>Time</th><th>Who</th><th>Approved by</th><th>Action</th><th>Detail</th></tr></thead>
        <tbody>{list.map((e, i) => <tr key={i}><td>{e.at}</td><td>{e.user}</td><td>{e.approver}</td><td>{e.action}</td><td>{e.detail}</td></tr>)}</tbody></table>
    </>
  );
}
