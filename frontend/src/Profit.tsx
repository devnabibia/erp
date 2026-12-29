import { useState, FormEvent } from "react";
import { api, money, fail, Product } from "./api";

type Line = { day: string; id: number; name: string; category: string; qty: number; revenue: number; cost: number; missing: number };
type Expense = { day: string; category: string; note: string; amount: number };
type Data = { sales: Line[]; expenses: Expense[] };

// Excel opens CSV. Text starting with = + - @ is quoted so it cannot run as a formula.
function download(name: string, rows: (string | number)[][]) {
  const cell = (v: string | number) => `"${(typeof v === "string" && /^[=+\-@]/.test(v) ? "'" + v : String(v)).replace(/"/g, '""')}"`;
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob(["\ufeff" + rows.map(r => r.map(cell).join(",")).join("\r\n")], { type: "text/csv" }));
  a.download = name;
  a.click();
  URL.revokeObjectURL(a.href);
}

export default function Profit({ products, reload }: { products: Product[]; reload: () => void }) {
  const today = new Date().toLocaleDateString("en-CA");
  const [from, setFrom] = useState(today.slice(0, 8) + "01");
  const [to, setTo] = useState(today);
  const [by, setBy] = useState<"day" | "name" | "category">("day");
  const [data, setData] = useState<Data | null>(null);
  const run = (e: FormEvent) => { e.preventDefault(); api<Data>(`profit?from=${from}&to=${to}`).then(setData).catch(fail); };
  const upload = (file?: File) => file?.text()
    .then(csv => api<{ count: number }>("import", { csv }))
    .then(r => { alert(`Imported ${r.count} products`); reload(); }).catch(fail);

  const groups = new Map<string, { qty: number; revenue: number; cost: number }>();
  data?.sales.forEach(l => {
    const key = l[by] || "No category";
    const g = groups.get(key) ?? { qty: 0, revenue: 0, cost: 0 };
    groups.set(key, { qty: g.qty + l.qty, revenue: g.revenue + l.revenue, cost: g.cost + l.cost });
  });
  const gross = data?.sales.reduce((t, l) => t + l.revenue - l.cost, 0) ?? 0;
  const spent = data?.expenses.reduce((t, x) => t + x.amount, 0) ?? 0;
  const sold = new Set(data?.sales.map(l => l.id));
  const slow = products.filter(p => p.stock > 0 && !sold.has(p.id));

  return (
    <>
      <h1>Profit and data</h1>
      <h2>Import products</h2>
      <p>CSV columns: barcode, name, price, and optionally vat, reorder, category, cost, stock. In Excel, use Save As and choose CSV.</p>
      <input type="file" accept=".csv" onChange={e => { upload(e.target.files?.[0]); e.target.value = ""; }} />
      <h2>Profit report</h2>
      <form onSubmit={run}>
        <input type="date" value={from} onChange={e => { setFrom(e.target.value); setData(null); }} required />
        <input type="date" value={to} onChange={e => { setTo(e.target.value); setData(null); }} required />
        <select value={by} onChange={e => setBy(e.target.value as typeof by)}><option value="day">By day</option><option value="name">By product</option><option value="category">By category</option></select>
        <button>Show report</button>
      </form>
      {data && <>
        <p>Gross profit {money(gross)}, expenses {money(spent)}, <strong>net {money(gross - spent)}</strong></p>
        {data.sales.some(l => l.missing) && <p className="low">Some products have no cost, so profit is overstated.</p>}
        <table><thead><tr><th>Group</th><th>Units</th><th>Sales excl. VAT</th><th>Cost</th><th>Gross profit</th></tr></thead>
          <tbody>{[...groups].map(([k, g]) => <tr key={k}><td>{k}</td><td>{g.qty}</td><td>{money(g.revenue)}</td><td>{money(g.cost)}</td><td>{money(g.revenue - g.cost)}</td></tr>)}</tbody></table>
        <div className="row">
          <button onClick={() => download(`sales-${from}-${to}.csv`, [["Day", "Product", "Category", "Units", "Sales excl. VAT", "Cost"], ...data.sales.map(l => [l.day, l.name, l.category, l.qty, l.revenue / 100, l.cost / 100])])}>Export sales</button>
          <button onClick={() => download(`expenses-${from}-${to}.csv`, [["Day", "Category", "Description", "Amount"], ...data.expenses.map(x => [x.day, x.category, x.note, x.amount / 100])])}>Export expenses</button>
          <button onClick={() => download("stock.csv", [["Barcode", "Product", "Price", "Stock"], ...products.map(p => [p.barcode, p.name, p.price / 100, p.stock])])}>Export current stock</button>
        </div>
        <h2>In stock but not sold in these dates</h2>
        <table><tbody>{slow.slice(0, 50).map(p => <tr key={p.id}><td>{p.name}</td><td>{p.stock} in stock</td></tr>)}</tbody></table>
        {slow.length > 50 && <p>And {slow.length - 50} more.</p>}
      </>}
    </>
  );
}
