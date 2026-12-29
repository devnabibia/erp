import { useEffect, useState, FormEvent } from "react";
import { api, money, fail, Product } from "./api";

type Move = { at: string; name: string; qty: number; reason: string };

export default function Inventory({ products, reload }: { products: Product[]; reload: () => void }) {
  const [moves, setMoves] = useState<Move[]>([]);
  useEffect(() => { api<Move[]>("moves").then(setMoves).catch(fail); }, [products]);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget, v = Object.fromEntries(new FormData(f));
    api("adjust", { product_id: Number(v.p), qty: Number(v.q), reason: v.r }).then(() => { f.reset(); reload(); }).catch(fail);
  };
  return (
    <>
      <p>Stock value at selling price: {money(products.reduce((t, p) => t + p.price * p.stock / p.per, 0))}.
        Items to reorder: {products.filter(p => p.stock <= p.reorder_at).length}</p>
      <h2>Adjust stock</h2>
      <form onSubmit={submit}>
        <select name="p" required>{products.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}</select>
        <input name="q" type="number" placeholder="+ or - quantity" required />
        <input name="r" placeholder="Reason (count, damage, expiry)" required />
        <button>Save adjustment</button>
      </form>
      <h2>Stock movements</h2>
      <table><tbody>{moves.map((m, i) => <tr key={i}><td>{m.at}</td><td>{m.name}</td><td>{m.qty > 0 ? "+" : ""}{m.qty}</td><td>{m.reason}</td></tr>)}</tbody></table>
    </>
  );
}
