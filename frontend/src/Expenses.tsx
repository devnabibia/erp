import { useEffect, useState, FormEvent } from "react";
import { api, money, cents, fail } from "./api";

type Expense = { id: number; at: string; by: string; category: string; note: string; amount: number; method: string; cancelled: number; today: number };
const methods: Record<string, string> = { till: "Cash from till", mpesa: "M-Pesa", bank: "Bank" };

export default function Expenses() {
  const [list, setList] = useState<Expense[]>([]);
  const load = () => api<Expense[]>("expenses").then(setList).catch(fail);
  useEffect(() => { load(); }, []);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget, v = Object.fromEntries(new FormData(f));
    api("expenses", { category: v.category, note: v.note, amount: cents(v.amount), method: v.method })
      .then(() => { f.reset(); load(); }).catch(fail);
  };
  const cancel = (id: number) => { if (confirm("Cancel this expense?")) api("expenses/cancel", { id }).then(load).catch(fail); };
  const today = list.filter(x => x.today && !x.cancelled).reduce((t, x) => t + x.amount, 0);
  return (
    <>
      <h1>Expenses</h1>
      <p>Spent today: <strong>{money(today)}</strong></p>
      <form onSubmit={submit}>
        <select name="category">{["Rent", "Utilities", "Salaries", "Transport", "Repairs", "Supplies", "Other"].map(c => <option key={c}>{c}</option>)}</select>
        <input name="note" placeholder="Description" required />
        <input name="amount" type="number" min="0.01" step="0.01" placeholder="Amount" required />
        <select name="method">{Object.entries(methods).map(([k, label]) => <option key={k} value={k}>{label}</option>)}</select>
        <button>Add expense</button>
      </form>
      <table><thead><tr><th>Time</th><th>Category</th><th>Description</th><th>Paid by</th><th>Amount</th><th>Recorded by</th><th></th></tr></thead>
        <tbody>{list.map(x => <tr key={x.id}><td>{x.at}</td><td>{x.category}</td><td>{x.note}</td><td>{methods[x.method]}</td>
          <td>{money(x.amount)}</td><td>{x.by}</td>
          <td>{x.cancelled ? "Cancelled" : <button onClick={() => cancel(x.id)}>Cancel</button>}</td></tr>)}</tbody></table>
    </>
  );
}
