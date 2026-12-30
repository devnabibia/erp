export type Product = { id: number; barcode: string; name: string; price: number; vat_bps: number; stock: number; reorder_at: number; per: number; promo_buy: number; promo_free: number; category: string };
export type Supplier = { id: number; name: string; phone: string };
export type Row = { method: string; count: number; total: number; vat: number };
export type Session = { token: string; role: "admin" | "cashier" };

let token = "";
export const setToken = (t: string) => { token = t; };
export async function api<T>(path: string, body?: unknown): Promise<T> {
  const r = await fetch("/api/" + path, {
    signal: AbortSignal.timeout(60_000),
    method: body ? "POST" : "GET",
    headers: { "content-type": "application/json", authorization: "Bearer " + token },
    body: body ? JSON.stringify(body) : undefined,
  }).catch(() => { throw new Error("No connection to the server. Check the network, then try again."); });
  if (r.status === 401 && token && path !== "login") {
    token = "";
    alert("Your session ended. Sign in again.");
    location.reload();
  }
  const data = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(data.error ?? "Request failed");
  return data;
}
export const money = (c: number) => (c / 100).toFixed(2);
export const cents = (s: unknown) => Math.round(Number(s) * 100);
export const fail = (e: Error) => alert(e.message);

