import { useEffect, useState, FormEvent } from "react";
import { api, money, cents, fail } from "./api";

export type Customer = { id: number; name: string; phone: string; limit: number; owed: number; points: number };

export default function Customers({ admin }: { admin: boolean }) {
  const [list, setList] = useState<Customer[]>([]);
  const load = () => api<Customer[]>("customers").then(setList).catch(fail);
  useEffect(() => { load(); }, []);
  const send = (path: string, make: (v: Record<string, string>) => object) => (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget;
    api(path, make(Object.fromEntries(new FormData(f)) as Record<string, string>)).then(() => { f.reset(); load(); }).catch(fail);
  };
  const options = list.map(c => <option key={c.id} value={c.id}>{c.name} ({c.phone})</option>);
  return (
    <>
      <h1>Customers</h1>
      <form onSubmit={send("customers", v => ({ name: v.name, phone: v.phone, limit: v.limit ? cents(v.limit) : null }))}>
        <input name="name" placeholder="Name" required />
        <input name="phone" placeholder="Phone" required />
        {admin && <input name="limit" type="number" min="0" step="0.01" placeholder="Credit limit" />}
        <button>Save customer</button>
      </form>
      <table><thead><tr><th>Name</th><th>Phone</th><th>Owes</th><th>Credit limit</th><th>Points</th></tr></thead>
        <tbody>{list.map(c => <tr key={c.id}><td>{c.name}</td><td>{c.phone}</td><td>{money(c.owed)}</td><td>{money(c.limit)}</td><td>{c.points}</td></tr>)}</tbody></table>
      <h2>Receive a debt payment</h2>
      <form onSubmit={send("repayments", v => ({ customer_id: Number(v.c), amount: cents(v.a), method: v.m }))}>
        <select name="c" required>{options}</select>
        <input name="a" type="number" min="0.01" step="0.01" placeholder="Amount" required />
        <select name="m"><option value="cash">Cash</option><option value="mpesa">M-Pesa</option><option value="bank">Bank</option></select>
        <button>Record payment</button>
      </form>
      {admin && <>
        <h2>Redeem points</h2>
        <form onSubmit={send("redemptions", v => ({ customer_id: Number(v.c), points: Number(v.points) }))}>
          <select name="c" required>{options}</select>
          <input name="points" type="number" min="1" placeholder="Points" required />
          <button>Redeem points</button>
        </form>
      </>}
    </>
  );
}
