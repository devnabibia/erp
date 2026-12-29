import { FormEvent } from "react";
import { api, fail, Product } from "./api";

export default function Options({ products, reload }: { products: Product[]; reload: () => void }) {
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const v = Object.fromEntries(new FormData(e.currentTarget));
    api("options", { product_id: Number(v.p), per: Number(v.per), promo_buy: Number(v.buy || 0), promo_free: Number(v.free || 0) })
      .then(() => { alert("Saved"); reload(); }).catch(fail);
  };
  return (
    <>
      <h2>Weighed goods and promotions</h2>
      <p>For weighed goods, enter stock in grams and prices per kg. Leave buy and free empty for no promotion.</p>
      <form onSubmit={submit}>
        <select name="p" required>{products.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}</select>
        <select name="per"><option value="1">Sold each</option><option value="1000">Sold by weight</option></select>
        <input name="buy" type="number" min="0" placeholder="Buy" />
        <input name="free" type="number" min="0" placeholder="Get free" />
        <button>Save options</button>
      </form>
    </>
  );
}
