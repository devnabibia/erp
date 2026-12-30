import { createRoot } from "react-dom/client";
import { useEffect, useState, FormEvent } from "react";
import "./style.css";
import { api, setToken, money, cents, fail, Product, Supplier, Row, Session } from "./api";
import Till from "./Till";
import Unmatched from "./Unmatched";
import { StaffList, Account, Activity } from "./Security";
import Profit from "./Profit";
import Options from "./Options";
import Suppliers from "./Suppliers";
import Stocktake from "./Stocktake";
import Customers from "./Customers";
import Records from "./Records";
import Expenses from "./Expenses";
import Dashboard from "./Dashboard";
import { Shifts, Transactions, Branches } from "./Ops";
import Inventory from "./Inventory";

function Form({ fields, button, onSave }: { fields: string[]; button: string; onSave: (v: Record<string, string>) => Promise<unknown> }) {
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget;
    onSave(Object.fromEntries(new FormData(f)) as Record<string, string>).then(() => f.reset()).catch(fail);
  };
  return (
    <form onSubmit={submit}>
      {fields.map(n => <input key={n} name={n} placeholder={n} required type={n.includes("password") ? "password" : "text"} />)}
      <button>{button}</button>
    </form>
  );
}

function App() {
  const [session, setSession] = useState<Session | null>(null);
  const [tab, setTab] = useState("Point of Sale");
  const [products, setProducts] = useState<Product[]>([]);
  const [suppliers, setSuppliers] = useState<Supplier[]>([]);
  const [report, setReport] = useState<Row[]>([]);
  const reload = () => {
    api<Product[]>("products").then(setProducts).catch(fail);
    if (session?.role !== "admin") return;
    api<Supplier[]>("suppliers").then(setSuppliers).catch(fail);
    api<Row[]>("report").then(setReport).catch(fail);
  };
  useEffect(() => { if (session) reload(); }, [session, tab]);

  if (!session) return (
    <main className="signin"><div><p aria-hidden="true" style={{ fontSize: "3rem", margin: 0 }}>🛒</p><h1>Supermarket ERP</h1><p>Welcome back. Sign in to start.</p>
      <Form fields={["username", "password"]} button="Sign in"
        onSave={v => api<Session>("login", v).then(s => { setToken(s.token); setSession(s); setTab(s.role === "admin" ? "Dashboard" : "Point of Sale"); })} /></div></main>
  );
  const tabs = session.role === "admin" ? ["Dashboard", "Point of Sale", "Customers", "Shifts", "Transactions", "Stock", "Expiry and count", "Edit records", "Purchasing", "Suppliers", "Expenses", "Branches", "Report", "Profit", "Staff", "Activity", "Account"] : ["Point of Sale", "Customers", "Shifts", "Transactions", "Account"];
  return (
    <>
      <div className="layout">
      <nav aria-label="Main">
        <strong>Supermarket ERP</strong>
        <ul>{tabs.map(t => <li key={t}><button className={t === tab ? "on" : ""} aria-current={t === tab ? "page" : undefined} onClick={() => setTab(t)}>{t}</button></li>)}</ul>
        <button onClick={() => api("logout", {}).catch(() => {}).finally(() => { localStorage.removeItem("pos-cart"); location.reload(); })}>Sign out</button>
      </nav>
      <main>
        {tab === "Dashboard" && <Dashboard products={products} go={setTab} />}
        {tab === "Point of Sale" && <Till products={products} reload={reload} />}
        {tab === "Stock" && <>
          <Form fields={["barcode", "name", "price", "vat %", "reorder at"]} button="Save product"
            onSave={v => api("products", { barcode: v.barcode, name: v.name, price: cents(v.price), vat_bps: cents(v["vat %"]), reorder_at: Number(v["reorder at"]) }).then(reload)} />
          <table><thead><tr><th>Barcode</th><th>Product</th><th>Price</th><th>In stock</th></tr></thead>
            <tbody>{products.map(p => <tr key={p.id} className={p.stock <= p.reorder_at ? "low" : ""}><td>{p.barcode}</td><td>{p.name}</td><td>{money(p.price)}</td><td>{p.stock}</td></tr>)}</tbody></table>
        </>}
        {tab === "Purchasing" && <>
          <h2>Add supplier</h2>
          <Form fields={["name", "phone"]} button="Add supplier" onSave={v => api("suppliers", v).then(reload)} />
          <h2>Receive stock</h2>
          <form onSubmit={e => {
            e.preventDefault();
            const f = e.currentTarget, v = Object.fromEntries(new FormData(f));
            api("purchases", { supplier_id: Number(v.s), product_id: Number(v.p), qty: Number(v.q), unit_cost: cents(v.c) })
              .then(() => { f.reset(); reload(); }).catch(fail);
          }}>
            <select name="s" required>{suppliers.map(s => <option key={s.id} value={s.id}>{s.name}</option>)}</select>
            <select name="p" required>{products.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}</select>
            <input name="q" type="number" min="1" placeholder="quantity" required />
            <input name="c" type="number" min="0" step="0.01" placeholder="unit cost" required />
            <button>Receive stock</button>
          </form>
        </>}
        {tab === "Stock" && <Options products={products} reload={reload} />}
        {tab === "Stock" && <Inventory products={products} reload={reload} />}
        {tab === "Shifts" && <Shifts />}
        {tab === "Transactions" && <Unmatched reload={reload} />}
        {tab === "Transactions" && <Transactions key={products.reduce((t, p) => t + p.stock, 0)} admin={session.role === "admin"} reload={reload} />}
        {tab === "Branches" && <Branches products={products} reload={reload} />}
        {tab === "Suppliers" && <Suppliers products={products} reload={reload} />}
        {tab === "Expiry and count" && <Stocktake products={products} reload={reload} />}
        {tab === "Customers" && <Customers admin={session.role === "admin"} />}
        {tab === "Edit records" && <Records products={products} reload={reload} />}
        {tab === "Expenses" && <Expenses />}
        {tab === "Staff" && <StaffList />}
        {tab === "Activity" && <Activity />}
        {tab === "Account" && <Account />}
        {tab === "Profit" && <Profit products={products} reload={reload} />}
        {tab === "Report" && <table><thead><tr><th>Paid by</th><th>Sales</th><th>Total</th><th>VAT included</th></tr></thead>
          <tbody>{report.map(r => <tr key={r.method}><td>{r.method}</td><td>{r.count}</td><td>{money(r.total)}</td><td>{money(r.vat)}</td></tr>)}</tbody></table>}
        {tab === "Staff" && <Form fields={["username", "password"]} button="Add cashier" onSave={v => api("users", { ...v, role: "cashier" })} />}
      </main>
      </div>
    </>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
