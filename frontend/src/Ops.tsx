import { useEffect, useState, FormEvent } from "react";
import { api, money, cents, fail, Product } from "./api";

type Shift = { id: number; cashier: string; opened: string; closed: string | null; float: number; expected: number | null; counted: number | null };
type Sale = { id: number; at: string; cashier: string; method: string; total: number; voided: number };
type Branch = { id: number; name: string; current: number };

const values = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); return Object.fromEntries(new FormData(e.currentTarget)) as Record<string, string>; };

export function Shifts() {
  const [list, setList] = useState<Shift[]>([]);
  const load = () => api<Shift[]>("shifts").then(setList).catch(fail);
  useEffect(() => { load(); }, []);
  const send = (path: string) => (e: FormEvent<HTMLFormElement>) => {
    const v = values(e), f = e.currentTarget;
    api(path, { amount: cents(v.amount) }).then(() => { f.reset(); load(); }).catch(fail);
  };
  return (
    <>
      <form onSubmit={send("shifts/open")}><input name="amount" type="number" min="0" step="0.01" placeholder="Opening cash" required /><button>Open shift</button></form>
      <form onSubmit={send("shifts/close")}><input name="amount" type="number" min="0" step="0.01" placeholder="Counted cash" required /><button>Close my shift</button></form>
      <table><thead><tr><th>Cashier</th><th>Opened</th><th>Closed</th><th>Expected</th><th>Counted</th><th>Over or short</th></tr></thead>
        <tbody>{list.map(s => <tr key={s.id}><td>{s.cashier}</td><td>{s.opened}</td><td>{s.closed ?? "Open"}</td>
          <td>{s.expected === null ? "" : money(s.expected)}</td><td>{s.counted === null ? "" : money(s.counted)}</td>
          <td className={s.counted! < s.expected! ? "low" : ""}>{s.closed ? money(s.counted! - s.expected!) : ""}</td></tr>)}</tbody></table>
    </>
  );
}

export function Transactions({ admin, reload }: { admin: boolean; reload: () => void }) {
  const [list, setList] = useState<Sale[]>([]);
  const load = () => api<Sale[]>("transactions").then(setList).catch(fail);
  useEffect(() => { load(); }, []);
  const [manager, setManager] = useState({ username: "", password: "" });
  const approval = admin ? undefined : manager;
  const done = () => setManager({ username: "", password: "" });
  const cancel = (id: number) => {
    const reason = prompt(`Reason for voiding sale #${id}`);
    if (reason) api("voids", { sale_id: id, reason, approval }).then(() => { load(); reload(); }).catch(fail).finally(done);
  };
  const giveBack = (e: FormEvent<HTMLFormElement>) => {
    const v = values(e), f = e.currentTarget;
    api<{ refund: number }>("returns", { sale_id: Number(v.sale), barcode: v.barcode, qty: Number(v.qty), approval })
      .then(r => { alert(`Refund ${money(r.refund)}`); f.reset(); reload(); }).catch(fail).finally(done);
  };
  return (
    <>
    {!admin && <form onSubmit={e => e.preventDefault()}>
      <input autoComplete="off" value={manager.username} onChange={e => setManager({ ...manager, username: e.target.value })} placeholder="Manager username" />
      <input type="password" autoComplete="new-password" value={manager.password} onChange={e => setManager({ ...manager, password: e.target.value })} placeholder="Manager password" />
    </form>}
    {<form onSubmit={giveBack}>
      <input name="sale" type="number" min="1" placeholder="Sale number" required />
      <input name="barcode" placeholder="Item barcode" required />
      <input name="qty" type="number" min="1" placeholder="Quantity" required />
      <button>Return item</button>
    </form>}
    <table><thead><tr><th>Sale</th><th>Time</th><th>Cashier</th><th>Paid by</th><th>Total</th><th></th></tr></thead>
      <tbody>{list.map(s => <tr key={s.id}><td>#{s.id}</td><td>{s.at}</td><td>{s.cashier}</td><td>{s.method}</td><td>{money(s.total)}</td>
        <td>{s.voided ? "Voided" : <button onClick={() => cancel(s.id)}>Void sale</button>}</td></tr>)}</tbody></table>
    </>
  );
}

export function Branches({ products, reload }: { products: Product[]; reload: () => void }) {
  const [list, setList] = useState<Branch[]>([]);
  const load = () => api<Branch[]>("branches").then(setList).catch(fail);
  useEffect(() => { load(); }, []);
  const post = (path: string, body: object) => api(path, body).then(() => { load(); reload(); }).catch(fail);
  const current = list.find(b => b.current);
  return (
    <>
      <p>You are working in <strong>{current?.name}</strong>. Stock, sales and new cashiers belong to this branch.</p>
      <select value={current?.id ?? ""} onChange={e => post("mybranch", { branch_id: Number(e.target.value) })}>
        {list.map(b => <option key={b.id} value={b.id}>{b.name}</option>)}</select>
      <h2>Add branch</h2>
      <form onSubmit={e => { const v = values(e), f = e.currentTarget; post("branches", v).then(() => f.reset()); }}>
        <input name="name" placeholder="Branch name" required /><button>Add branch</button></form>
      <h2>Send stock to another branch</h2>
      <form onSubmit={e => { const v = values(e); post("transfers", { to: Number(v.to), product_id: Number(v.p), qty: Number(v.q) }); }}>
        <select name="p" required>{products.map(p => <option key={p.id} value={p.id}>{p.name} ({p.stock})</option>)}</select>
        <select name="to" required>{list.filter(b => !b.current).map(b => <option key={b.id} value={b.id}>{b.name}</option>)}</select>
        <input name="q" type="number" min="1" placeholder="Quantity" required /><button>Send stock</button>
      </form>
    </>
  );
}
