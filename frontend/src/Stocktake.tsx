import { useEffect, useState, FormEvent } from "react";
import { api, fail, Product } from "./api";

type Expiring = { name: string; expiry: string; qty: number; expired: boolean };
type Counted = { product_id: number; name: string; expected: number; qty: number };

export default function Stocktake({ products, reload }: { products: Product[]; reload: () => void }) {
  const [list, setList] = useState<Expiring[]>([]);
  const [counts, setCounts] = useState<Counted[]>([]);
  const [code, setCode] = useState("");
  const load = () => api<Expiring[]>("expiring").then(setList).catch(fail);
  useEffect(() => { load(); }, [products]);

  const addBatch = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget, v = Object.fromEntries(new FormData(f));
    api("batches", { product_id: Number(v.p), expiry: v.expiry, qty: Number(v.qty) }).then(() => { f.reset(); load(); }).catch(fail);
  };
  // Each scan adds one; the number can also be typed.
  const scan = (e: FormEvent) => {
    e.preventDefault();
    const p = products.find(p => p.barcode === code.trim());
    if (!p) return alert("No product with that barcode");
    setCounts(c => c.some(x => x.product_id === p.id)
      ? c.map(x => x.product_id === p.id ? { ...x, qty: x.qty + 1 } : x)
      : [{ product_id: p.id, name: p.name, expected: p.stock, qty: 1 }, ...c]);
    setCode("");
  };
  const save = () => {
    if (confirm(`Set stock for ${counts.length} products to the counted numbers?`))
      api<{ changed: number }>("count", { items: counts }).then(r => { alert(`${r.changed} products corrected`); setCounts([]); reload(); }).catch(fail);
  };

  return (
    <>
      <h1>Expiry and stock count</h1>
      <h2>Expired or expiring within 30 days</h2>
      {list.length ? <table><tbody>{list.map((x, i) => <tr key={i} className={x.expired ? "low" : ""}><td>{x.name}</td><td>{x.expiry}{x.expired && " (expired)"}</td><td>about {x.qty}</td></tr>)}</tbody></table> : <p>Nothing is expiring soon.</p>}
      <h2>Record an expiry date</h2>
      <form onSubmit={addBatch}>
        <select name="p" required>{products.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}</select>
        <input name="expiry" type="date" required />
        <input name="qty" type="number" min="1" placeholder="Quantity (grams if weighed)" required />
        <button>Save date</button>
      </form>
      <h2>Stock count</h2>
      <p>Scan each item, or scan once and type the total. Leave this page open until you save.</p>
      <form onSubmit={scan}><input value={code} onChange={e => setCode(e.target.value)} placeholder="Scan barcode" /><button>Add</button></form>
      <table><tbody>{counts.map(c => <tr key={c.product_id}><td>{c.name}</td><td>system {c.expected}</td>
        <td><input type="number" min="0" value={c.qty} onChange={e => setCounts(counts.map(x => x.product_id === c.product_id ? { ...x, qty: Number(e.target.value) } : x))} /></td>
        <td><button onClick={() => setCounts(counts.filter(x => x.product_id !== c.product_id))}>Remove</button></td></tr>)}</tbody></table>
      {counts.length > 0 && <button className="on" onClick={save}>Save count</button>}
    </>
  );
}
