import { useEffect, useState, FormEvent } from "react";
import { api, cents, money, fail, Product } from "./api";

type Row = { id: number; name: string; code: string; price?: number; vat_bps?: number; reorder_at?: number; category?: string; limit?: number };
type Kind = "product" | "customer" | "supplier";
type Contact = { id: number; name: string; phone: string; limit?: number };

export default function Records({ products, reload }: { products: Product[]; reload: () => void }) {
  const [kind, setKind] = useState<Kind>("product");
  const [contacts, setContacts] = useState<Contact[]>([]);
  const [editing, setEditing] = useState<Row | null>(null);
  const [search, setSearch] = useState("");
  const load = () => { if (kind !== "product") api<Contact[]>(`${kind}s`).then(setContacts).catch(fail); };
  useEffect(() => { setEditing(null); setContacts([]); load(); }, [kind]);
  const rows: Row[] = kind === "product"
    ? products.map(p => ({ ...p, code: p.barcode }))
    : contacts.map(c => ({ ...c, code: c.phone }));
  const shown = rows.filter(r => `${r.name} ${r.code}`.toLowerCase().includes(search.toLowerCase())).slice(0, 100);
  const done = () => { setEditing(null); load(); reload(); };
  const save = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const v = Object.fromEntries(new FormData(e.currentTarget)) as Record<string, string>;
    api("edit", { kind, id: editing!.id, name: v.name, code: v.code, category: v.category ?? "",
      price: cents(v.price ?? 0), vat_bps: cents(v.vat ?? 0), reorder_at: Number(v.reorder ?? 0), limit: cents(v.limit ?? 0) }).then(done).catch(fail);
  };
  const remove = (r: Row) => { if (confirm(`Remove ${r.name}?`)) api("remove", { kind, id: r.id }).then(done).catch(fail); };
  const field = (label: string, name: string, value: string | number, type = "text") =>
    <label>{label} <input name={name} type={type} step={type === "number" ? "0.01" : undefined} min="0" defaultValue={value} required={name !== "category" && !(name === "code" && kind === "supplier")} /></label>;

  return (
    <>
      <h1>Edit records</h1>
      <div className="row">
        {(["product", "customer", "supplier"] as const).map(k => <button key={k} className={k === kind ? "on" : ""} onClick={() => setKind(k)}>{k[0].toUpperCase() + k.slice(1)}s</button>)}
        <input placeholder="Search" value={search} onChange={e => setSearch(e.target.value)} />
      </div>
      {editing && <form key={`${kind}-${editing.id}`} onSubmit={save}>
        {field("Name", "name", editing.name)}
        {field(kind === "product" ? "Barcode" : "Phone", "code", editing.code)}
        {kind === "product" && <>
          {field("Price", "price", editing.price! / 100, "number")}
          {field("VAT %", "vat", editing.vat_bps! / 100, "number")}
          {field("Reorder at", "reorder", editing.reorder_at!, "number")}
          {field("Category", "category", editing.category ?? "")}
        </>}
        {kind === "customer" && field("Credit limit", "limit", editing.limit! / 100, "number")}
        <button>Save changes</button>
        <button type="button" onClick={() => setEditing(null)}>Cancel</button>
      </form>}
      <table><tbody>{shown.map(r => <tr key={r.id}><td>{r.name}</td><td>{r.code}</td><td>{r.price !== undefined && money(r.price)}</td>
        <td><button onClick={() => setEditing(r)}>Edit</button> <button onClick={() => remove(r)}>Remove</button></td></tr>)}</tbody></table>
    </>
  );
}
