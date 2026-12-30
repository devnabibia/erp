import { useEffect, useState } from "react";
import { api, money, fail, Product } from "./api";

type Data = { week: { day: string; total: number; count: number }[]; top: { name: string; qty: number }[] };

// Counts up to the value, unless the person prefers less motion.
function useCountUp(target: number) {
  const [value, setValue] = useState(0);
  useEffect(() => {
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) { setValue(target); return; }
    let frame = 0;
    const start = performance.now();
    const step = (now: number) => {
      const t = Math.max(0, Math.min(1, (now - start) / 800));
      setValue(Math.round(target * (1 - (1 - t) ** 3)));
      if (t < 1) frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  }, [target]);
  return value;
}

function Card({ tone, icon, label, value, format = String }: { tone: string; icon: string; label: string; value: number; format?: (n: number) => string }) {
  const shown = useCountUp(value);
  return <div className={`card ${tone}`}><span aria-hidden="true">{icon}</span>{label}<b>{format(shown)}</b></div>;
}

export default function Dashboard({ products, go }: { products: Product[]; go: (tab: string) => void }) {
  const [data, setData] = useState<Data | null>(null);
  useEffect(() => { api<Data>("dashboard").then(setData).catch(fail); }, []);
  if (!data) return <p>Loading your shop…</p>;
  const today = data.week[data.week.length - 1];
  const yesterday = data.week[data.week.length - 2];
  const max = Math.max(1, ...data.week.map(d => d.total));
  const best = Math.max(1, ...data.top.map(t => t.qty));
  const low = products.filter(p => p.stock <= p.reorder_at);
  const hour = new Date().getHours();
  const change = yesterday?.total ? Math.round((today.total - yesterday.total) / yesterday.total * 100) : null;
  return (
    <div className="home">
      <header className="hero">
        <h1>{hour < 12 ? "Good morning" : hour < 17 ? "Good afternoon" : "Good evening"} 👋</h1>
        <p>{new Date().toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" })}.{" "}
          {today.count === 0 ? "No sales yet today." : `${today.count} ${today.count === 1 ? "sale" : "sales"} so far.`}
          {change !== null && today.count > 0 && ` ${change >= 0 ? "▲" : "▼"} ${Math.abs(change)}% against all of yesterday.`}</p>
        <div className="actions">
          {([["🛒", "Point of Sale"], ["📦", "Stock"], ["🚚", "Suppliers"], ["📈", "Profit"]] as const).map(([icon, tab]) =>
            <button key={tab} onClick={() => go(tab)}><span aria-hidden="true">{icon}</span> {tab}</button>)}
        </div>
      </header>
      <div className="cards">
        <Card tone="green" icon="💰" label="Sales today" value={today.total} format={money} />
        <Card tone="blue" icon="🧾" label="Transactions today" value={today.count} />
        <Card tone="amber" icon="⚠️" label="Items to reorder" value={low.length} />
        <Card tone="violet" icon="🏬" label="Stock value" value={Math.round(products.reduce((t, p) => t + p.price * p.stock / p.per, 0))} format={money} />
      </div>
      <div className="panels">
        <section>
          <h2>Last 7 days</h2>
          <div className="chart">{data.week.map((d, i) => (
            <div key={d.day} title={`${d.day}: ${money(d.total)}`}>
              <small>{money(d.total)}</small>
              <i className={i === data.week.length - 1 ? "today" : ""} style={{ height: `${Math.max(0, d.total) / max * 130 + 4}px`, animationDelay: `${i * 70}ms` }} />
              <small>{new Date(d.day + "T12:00:00").toLocaleDateString(undefined, { weekday: "short" })}</small>
            </div>))}</div>
        </section>
        <section>
          <h2>Top sellers this week</h2>
          {data.top.length ? data.top.map((t, i) => (
            <div className="seller" key={t.name}><span>{["🥇", "🥈", "🥉"][i] ?? "⭐"} {t.name}</span><small>{t.qty} sold</small>
              <i style={{ width: `${t.qty / best * 100}%` }} /></div>)) : <p>Your best sellers will appear after the first sale.</p>}
        </section>
        <section>
          <h2>Running low</h2>
          {low.length ? low.slice(0, 6).map(p => <p key={p.id} className="chip">{p.name} <b>{p.stock}{p.per > 1 ? " g" : ""} left</b></p>) : <p>✅ Shelves look good.</p>}
          {low.length > 6 && <button onClick={() => go("Stock")}>See all {low.length}</button>}
        </section>
      </div>
    </div>
  );
}
