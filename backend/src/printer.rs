// ESC/POS over the network (port 9100 on most thermal printers). Set PRINTER_ADDR=192.168.x.x:9100.
use super::*;
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

fn ascii(s: &str) -> String { s.chars().map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '?' }).collect() }
fn money(c: i64) -> String { format!("{}{}.{:02}", if c < 0 { "-" } else { "" }, c.abs() / 100, c.abs() % 100) }

fn send(addr: &str, data: &[u8]) -> std::io::Result<()> {
    let target = addr.to_socket_addrs()?.next().ok_or(std::io::ErrorKind::NotFound)?;
    let mut stream = TcpStream::connect_timeout(&target, Duration::from_secs(3))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(data)
}

#[derive(Deserialize)]
pub struct Print { sale_id: i64 }
pub async fn receipt(State(app): State<App>, u: User, Json(p): Json<Print>) -> Res {
    let Ok(addr) = std::env::var("PRINTER_ADDR") else { return Ok(Json(json!({ "printed": false }))) };
    let data = {
        let db = app.db();
        let (at, total, vat, credit, cash, method, fresh): (String, i64, i64, i64, i64, String, bool) = db.query_row(
            "SELECT datetime(at,'+3 hours'),total,vat,credit,cash_part,method,at>datetime('now','-2 minutes') FROM sales
             WHERE id=?1 AND branch_id=?2 AND (?3='admin' OR user_id=?4)", params![p.sale_id, u.branch, u.role, u.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
            .optional()?.ok_or_else(|| bad("Sale not found"))?;
        let shop = std::env::var("SHOP_NAME").unwrap_or_else(|_| "Supermarket".into());
        let mut out = b"\x1b@\x1ba\x01".to_vec();
        out.extend(format!("{}\nReceipt #{}\n{at}\n\x1ba\x00", ascii(&shop), p.sale_id).bytes());
        let mut q = db.prepare("SELECT p.name,i.qty,p.per,i.amount FROM sale_items i JOIN products p ON p.id=i.product_id WHERE i.sale_id=?1")?;
        let lines = q.query_map([p.sale_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))?;
        for line in lines {
            let (name, qty, per, amount) = line?;
            out.extend(format!("{}\n  {qty}{} {:>16}\n", ascii(&name), if per > 1 { " g" } else { " x" }, money(amount)).bytes());
        }
        let paid = if credit > 0 { "credit".into() } else if cash > 0 { format!("cash {} + {method}", money(cash)) } else { method.clone() };
        out.extend(format!("\nTOTAL {}\nVAT included {}\nPaid: {paid}\n\n\n\n\x1dVB\x00", money(total), money(vat)).bytes());
        // Open the drawer only for a new sale that took cash, so reprints cannot open it.
        if fresh && credit == 0 && (method == "cash" || cash > 0) { out.extend(b"\x1bp\x00\x19\xfa"); }
        out
    };
    tokio::task::spawn_blocking(move || send(&addr, &data)).await.map_err(|_| bad("Printing failed"))?
        .map_err(|_| bad("Could not reach the receipt printer. The sale is saved."))?;
    Ok(Json(json!({ "printed": true })))
}
