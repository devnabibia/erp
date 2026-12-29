import { useEffect, useState } from "react";
import { api, money, fail } from "./api";

type Payment = { checkout_id: string; at: string; cashier: string; phone: string; amount: number };

export default function Unmatched({ reload }: { reload: () => void }) {
  const [list, setList] = useState<Payment[]>([]);
  const [busy, setBusy] = useState("");
  const load = () => api<Payment[]>("mpesa/unmatched").then(setList).catch(fail);
  useEffect(() => { load(); }, []);
  const check = (id: string) => {
    setBusy(id);
    api<{ status: string; id?: number; reason?: string }>("mpesa/check", { checkout_id: id })
      .then(r => {
        alert(r.status === "paid" ? `Paid. Recorded as sale #${r.id}` : r.status === "failed" ? `Not paid: ${r.reason}` : "Still pending. Check again shortly.");
        load(); reload();
      })
      .catch(fail).finally(() => setBusy(""));
  };
  if (!list.length) return null;
  return (
    <>
      <h2>M-Pesa requests without a sale</h2>
      <p>Check each one before asking the customer to pay again. You need an open shift.</p>
      <table><thead><tr><th>Time</th><th>Cashier</th><th>Phone</th><th>Amount</th><th></th></tr></thead>
        <tbody>{list.map(p => <tr key={p.checkout_id}><td>{p.at}</td><td>{p.cashier}</td><td>{p.phone}</td><td>{money(p.amount)}</td>
          <td><button disabled={!!busy} onClick={() => check(p.checkout_id)}>Check payment</button></td></tr>)}</tbody></table>
      <h2>Sales</h2>
    </>
  );
}
