import { useEffect, useRef, useState, FormEvent } from "react";
import { api, money, cents, fail, Product } from "./api";

type Cart = Record<number, number>;

// Same rule as pricing::line in the backend, which has the final say.
const lineAmount = (p: Product, qty: number, pct: number) => {
  const promo = p.per === 1 && p.promo_buy > 0 && p.promo_free > 0 ? Math.floor(qty / (p.promo_buy + p.promo_free)) * p.promo_free * p.price : 0;
  const net = Math.floor((p.price * qty + p.per / 2) / p.per) - promo;
  return net - Math.floor((net * pct + 50) / 100);
};
type Receipt = { id: number; total: number; vat: number; paid: number; method: string; at: string; lines: { name: string; qty: number; amount: number }[] };

// Carts survive switching tabs and reloading. Storage failures are ignored.
function useStored<T>(key: string, initial: T) {
  const [value, set] = useState<T>(() => {
    try { return JSON.parse(localStorage.getItem(key) ?? "null") ?? initial; } catch { return initial; }
  });
  useEffect(() => { try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* storage unavailable */ } }, [key, value]);
  return [value, set] as const;
}

export default function Till({ products, reload }: { products: Product[]; reload: () => void }) {
  const [cart, setCart] = useStored<Cart>("pos-cart", {});
  const [held, setHeld] = useStored<Cart[]>("pos-held", []);
  const [off, setOff] = useStored<Cart>("pos-discounts", {});
  const [manager, setManager] = useState({ username: "", password: "" });
  const [query, setQuery] = useState("");
  const [method, setMethod] = useState("cash");
  const [tendered, setTendered] = useState("");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const [receipt, setReceipt] = useState<Receipt | null>(null);
  const [phone, setPhone] = useState("");
  const [pending, setPending] = useStored<{ id: string; lines: Receipt["lines"] } | null>("pos-mpesa", null);
  const [attempt, setAttempt] = useStored<{ cart: string; key: string } | null>("pos-attempt", null);
  const [waiting, setWaiting] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const payButton = useRef<HTMLButtonElement>(null);

  const lines = products.filter(p => cart[p.id]);
  const total = lines.reduce((t, p) => t + lineAmount(p, cart[p.id], off[p.id] ?? 0), 0);
  const approval = manager.username ? manager : undefined;
  const paid = method === "cash" ? cents(tendered) : total;
  const short = lines.some(p => cart[p.id] > p.stock);
  const q = query.trim().toLowerCase().replace(/^\d+\s*\*\s*/, "");
  const shown = products.filter(p => p.name.toLowerCase().includes(q) || p.barcode.toLowerCase().includes(q)).slice(0, 24);

  const set = (p: Product, n: number) => {
    const qty = Math.min(p.stock, Math.max(0, Math.floor(n)));
    setNote(n > p.stock ? `Only ${p.stock} of ${p.name} in stock` : "");
    setCart(c => { const next = { ...c, [p.id]: qty }; if (!qty) delete next[p.id]; return next; });
  };
  const add = (p: Product, n = 1) => {
    if (p.per > 1) n = Number(prompt(`Weight of ${p.name} in grams`) ?? 0);
    set(p, (cart[p.id] ?? 0) + n); setQuery(""); setReceipt(null); search.current?.focus(); };
  // "3*barcode" adds three at once.
  const scan = (e: FormEvent) => {
    e.preventDefault();
    const p = products.find(p => p.barcode.toLowerCase() === q) ?? (q && shown.length === 1 ? shown[0] : undefined);
    if (p) add(p, Number(query.match(/^\s*(\d+)\s*\*/)?.[1] ?? 1));
    else setNote("No single match. Tap a product below.");
  };
  const clear = () => { setOff({}); setManager({ username: "", password: "" }); setAttempt(null); setCart({}); setTendered(""); setNote(""); };
  const hold = () => { setHeld([...held, cart]); clear(); };
  const resume = (i: number) => { setCart(held[i]); setHeld(held.filter((_, j) => j !== i)); };
  const pay = () => {
    setBusy(true);
    setNote("");
    const sold = lines.map(p => ({ name: p.per > 1 ? `${p.name} (grams)` : p.name, qty: cart[p.id], amount: lineAmount(p, cart[p.id], off[p.id] ?? 0) }));
    const items = lines.map(p => ({ product_id: p.id, qty: cart[p.id], discount: off[p.id] ?? 0 }));
    if (method === "mpesa" && phone.trim()) {
      api<{ checkout_id: string }>("mpesa/start", { phone, items, approval })
        .then(r => { setPending({ id: r.checkout_id, lines: sold }); setWaiting("Request sent to the customer's phone"); setPhone(""); })
        .catch(fail).finally(() => setBusy(false));
      return;
    }
    // The same cart retried after a lost reply reuses its key, so it is saved once.
    const signature = method + JSON.stringify(items);
    const key = attempt?.cart === signature ? attempt.key : `${Date.now()}-${Math.random().toString(36).slice(2)}`;
    setAttempt({ cart: signature, key });
    api<{ id: number; total: number; vat: number }>("sales", { method, items, key, approval })
      .then(s => { setAttempt(null); finish(s, sold, method, method === "cash" ? paid : s.total); })
      .catch(fail).finally(() => setBusy(false));
  };

  const finish = (s: { id: number; total: number; vat: number }, sold: Receipt["lines"], how: string, given: number) => {
    setReceipt({ ...s, method: how, at: new Date().toLocaleString(), paid: given, lines: sold }); clear(); reload();
  };
  const check = async () => {
    if (!pending) return;
    const r = await api<{ status: string; reason?: string; id: number; total: number; vat: number }>("mpesa/check", { checkout_id: pending.id });
    if (r.status === "paid") { finish(r, pending.lines, "M-Pesa", r.total); setPending(null); setWaiting(""); }
    else if (r.status === "failed") { setPending(null); setWaiting(""); setNote(`M-Pesa: ${r.reason}`); }
    else setWaiting("Waiting for the customer to enter their PIN");
  };
  // Poll every 8 seconds; querying too soon gets rate limited.
  useEffect(() => {
    if (!pending) return;
    const t = setInterval(() => { check().catch(e => setWaiting(e.message)); }, 8000);
    return () => clearInterval(t);
  }, [pending?.id]);

  useEffect(() => {
    const keys = (e: KeyboardEvent) => {
      if (e.key === "F2") { e.preventDefault(); search.current?.focus(); }
      if (e.key === "F9") { e.preventDefault(); payButton.current?.click(); }
    };
    window.addEventListener("keydown", keys);
    return () => window.removeEventListener("keydown", keys);
  }, []);

  return (
    <div className="pos">
      <section>
        <form onSubmit={scan}>
          <input ref={search} className="search" autoFocus value={query} onChange={e => setQuery(e.target.value)} placeholder="Scan or search (F2). Use 3*code for three" />
          <button>Add item</button>
        </form>
        {note && <p className="low" role="status">{note}</p>}
        <div className="tiles">{shown.map(p => (
          <button key={p.id} disabled={!p.stock} onClick={() => add(p)}>{p.name}<b>{money(p.price)}</b><small>{p.stock ? `${p.stock}${p.per > 1 ? " g" : ""} in stock` : "Out of stock"}</small></button>
        ))}</div>
      </section>
      <aside>
        {held.map((c, i) => <button key={i} disabled={lines.length > 0} onClick={() => resume(i)}>Resume held sale {i + 1} ({Object.keys(c).length} items)</button>)}
        <table><tbody>{lines.map(p => (
          <tr key={p.id} className={cart[p.id] > p.stock ? "low" : ""}><td>{p.name}<br /><small>{money(p.price)} {p.per > 1 ? "per kg" : "each"}{p.promo_free > 0 && `, buy ${p.promo_buy} get ${p.promo_free}`}</small><br /><input type="number" min="0" max="100" style={{ width: 70 }} placeholder="% off" aria-label={`Discount percent for ${p.name}`} value={off[p.id] || ""} onChange={e => setOff({ ...off, [p.id]: Math.min(100, Math.max(0, Math.floor(Number(e.target.value)))) })} /></td>
            <td className="qty">{p.per > 1 ? <><input type="number" min="0" style={{ width: 90 }} value={cart[p.id]} onChange={e => set(p, Number(e.target.value))} /> g</> : <><button aria-label={`One less ${p.name}`} onClick={() => set(p, cart[p.id] - 1)}>-</button> {cart[p.id]} <button aria-label={`One more ${p.name}`} onClick={() => set(p, cart[p.id] + 1)}>+</button></>}</td>
            <td>{money(lineAmount(p, cart[p.id], off[p.id] ?? 0))}</td></tr>
        ))}</tbody></table>
        {!lines.length && <p>Cart is empty.</p>}
        <p className="total">{money(total)}</p>
        {lines.some(p => off[p.id] > 0) && <div className="row">
          <input autoComplete="off" value={manager.username} onChange={e => setManager({ ...manager, username: e.target.value })} placeholder="Manager, for large discounts" />
          <input type="password" autoComplete="new-password" value={manager.password} onChange={e => setManager({ ...manager, password: e.target.value })} placeholder="Manager password" />
        </div>}
        <div className="row">{["cash", "mpesa", "card"].map(m => <button key={m} className={m === method ? "on" : ""} onClick={() => setMethod(m)}>{m === "mpesa" ? "M-Pesa" : m[0].toUpperCase() + m.slice(1)}</button>)}</div>
        {method === "cash" && <div className="row">
          <input type="number" min="0" step="0.01" value={tendered} onChange={e => setTendered(e.target.value)} placeholder="Cash received" />
          <button onClick={() => setTendered((total / 100).toFixed(2))}>Exact</button>
          {[100, 200, 500, 1000].filter(n => n * 100 > total).map(n => <button key={n} onClick={() => setTendered(String(n))}>{n}</button>)}
        </div>}
        {method === "cash" && total > 0 && <p>{paid >= total ? `Change: ${money(paid - total)}` : `Still due: ${money(total - paid)}`}</p>}
        {method === "mpesa" && !pending && <div className="row">
          <input type="tel" value={phone} onChange={e => setPhone(e.target.value)} placeholder="Customer phone, 07..." />
        </div>}
        {pending && <div role="status"><p>{waiting || "Payment request in progress"}</p>
          <div className="row"><button onClick={() => check().catch(fail)}>Check now</button>
          <button onClick={() => confirm("Stop waiting? The customer may still pay. Check their M-Pesa message first.") && setPending(null)}>Stop waiting</button></div></div>}
        <div className="row">
          <button ref={payButton} className="on" disabled={busy || !!pending || short || !lines.length || paid < total} onClick={pay}>Complete sale (F9)</button>
          <button disabled={!lines.length || !!pending} onClick={hold}>Hold</button>
          <button disabled={!lines.length || !!pending} onClick={() => confirm("Clear this cart?") && clear()}>Clear</button>
        </div>
        {receipt && (
          <section className="receipt">
            <h3>Receipt #{receipt.id}</h3>
            <p>{receipt.at}</p>
            <table><tbody>{receipt.lines.map((l, i) => <tr key={i}><td>{l.qty} x {l.name}</td><td>{money(l.amount)}</td></tr>)}</tbody></table>
            <p>Total {money(receipt.total)} (VAT {money(receipt.vat)})<br />Paid by {receipt.method} {money(receipt.paid)}, change {money(receipt.paid - receipt.total)}</p>
            <button onClick={() => window.print()}>Print receipt</button>
          </section>
        )}
      </aside>
    </div>
  );
}
