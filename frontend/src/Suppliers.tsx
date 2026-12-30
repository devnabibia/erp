import { useEffect, useState, FormEvent } from "react";
import { api, money, cents, fail, Product } from "./api";

type Data = {
  orders: { id: number; supplier: string; product: string; qty: number; unit_cost: number; status: string }[];
  balances: { id: number; name: string; owed: number }[];
};

export default function Suppliers({ products, reload }: { products: Product[]; reload: () => void }) {
  const [data, setData] = useState<Data>({ orders: [], balances: [] });
  const load = () => api<Data>("supply").then(setData).catch(fail);
  useEffect(() => { load(); }, []);
  const send = (path: string, make: (v: Record<string, string>) => object) => (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget;
    api(path, make(Object.fromEntries(new FormData(f)) as Record<string, string>)).then(() => { f.reset(); load(); }).catch(fail);
  };
  const [lines, setLines] = useState<{ product_id: number; qty: number; unit_cost: number }[]>([]);
  const [supplier, setSupplier] = useState(0);
  const addLine = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget, v = Object.fromEntries(new FormData(f));
    setLines([...lines, { product_id: Number(v.p), qty: Number(v.q), unit_cost: cents(v.c) }]);
    f.reset();
  };
  const createOrder = () => api("orders", { supplier_id: supplier || data.balances[0]?.id, lines }).then(() => { setLines([]); load(); }).catch(fail);
  const orders = [...new Set(data.orders.map(o => o.id))].map(id => data.orders.filter(o => o.id === id));
  const close = (id: number, received: boolean) => {
    if (confirm(received ? "Receive this order into stock?" : "Cancel this order?"))
      api("orders/close", { id, received }).then(() => { load(); reload(); }).catch(fail);
  };
  const supplierOptions = data.balances.map(s => <option key={s.id} value={s.id}>{s.name}</option>);
  return (
    <>
      <h1>Suppliers</h1>
      <h2>New purchase order</h2>
      <select aria-label="Supplier" value={supplier || ""} onChange={e => setSupplier(Number(e.target.value))}>{supplierOptions}</select>
      <form onSubmit={addLine}>
        <select name="p" required>{products.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}</select>
        <input name="q" type="number" min="1" placeholder="Quantity (grams if weighed)" required />
        <input name="c" type="number" min="0" step="0.01" placeholder="Unit or per kg cost" required />
        <button>Add product</button>
      </form>
      {lines.map((l, i) => <p key={i}>{l.qty} of {products.find(p => p.id === l.product_id)?.name} at {money(l.unit_cost)} <button onClick={() => setLines(lines.filter((_, j) => j !== i))}>Remove</button></p>)}
      {lines.length > 0 && <button className="on" onClick={createOrder}>Create order</button>}
      <table><tbody>{orders.map(group => <tr key={group[0].id}><td>#{group[0].id}</td><td>{group[0].supplier}</td>
        <td>{group.map((o, i) => <div key={i}>{o.qty} of {o.product} at {money(o.unit_cost)}</div>)}</td>
        <td>{group[0].status !== "open" ? group[0].status : <><button onClick={() => close(group[0].id, true)}>Receive</button> <button onClick={() => close(group[0].id, false)}>Cancel</button></>}</td></tr>)}</tbody></table>
      <h2>Balances</h2>
      <table><tbody>{data.balances.map(s => <tr key={s.id}><td>{s.name}</td><td>{money(s.owed)} owed</td></tr>)}</tbody></table>
      <h2>Record a payment</h2>
      <form onSubmit={send("supplier-payments", v => ({ supplier_id: Number(v.s), amount: cents(v.a), method: v.m }))}>
        <select name="s" required>{supplierOptions}</select>
        <input name="a" type="number" min="0.01" step="0.01" placeholder="Amount" required />
        <select name="m"><option value="bank">Bank</option><option value="mpesa">M-Pesa</option><option value="till">Cash from till</option></select>
        <button>Record payment</button>
      </form>
    </>
  );
}
