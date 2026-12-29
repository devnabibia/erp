import { useEffect, useState } from "react";
import { api, money, fail, Product } from "./api";

type Data = { week: { day: string; total: number; count: number }[]; top: { name: string; qty: number }[] };

export default function Dashboard({ products }: { products: Product[] }) {
  const [data, setData] = useState<Data | null>(null);
  useEffect(() => { api<Data>("dashboard").then(setData).catch(fail); }, []);
  if (!data) return <p>Loading dashboard</p>;
  const today = data.week[data.week.length - 1];
  const max = Math.max(1, ...data.week.map(d => d.total));
  const low = products.filter(p => p.stock <= p.reorder_at);
  return (
    <>
      <h1>Dashboard</h1>
      <div className="cards">
        <div>Sales today<b>{money(today.total)}</b></div>
        <div>Transactions today<b>{today.count}</b></div>
        <div>Items to reorder<b>{low.length}</b></div>
        <div>Stock value at selling price<b>{money(products.reduce((t, p) => t + p.price * p.stock / p.per, 0))}</b></div>
      </div>
      <h2>Last 7 days</h2>
      <table><tbody>{data.week.map(d => <tr key={d.day}><td>{d.day}</td>
        <td style={{ width: "60%" }}><div className="bar" style={{ width: `${Math.max(0, d.total) / max * 100}%` }} /></td>
        <td>{money(d.total)}</td></tr>)}</tbody></table>
      <h2>Top sellers this week</h2>
      {data.top.length ? <table><tbody>{data.top.map(t => <tr key={t.name}><td>{t.name}</td><td>{t.qty} sold</td></tr>)}</tbody></table> : <p>No sales yet.</p>}
      <h2>Low stock</h2>
      {low.length ? <table><tbody>{low.map(p => <tr key={p.id}><td>{p.name}</td><td className="low">{p.stock} left</td></tr>)}</tbody></table> : <p>Nothing needs reordering.</p>}
    </>
  );
}
