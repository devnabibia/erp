# Supermarket ERP

    cd frontend && npm install && npm run build
    cd ../backend && ADMIN_PASSWORD='choose-a-strong-one' cargo run --release

Open http://127.0.0.1:8080 and sign in as `admin`.
It listens on this computer only; put HTTPS in front before opening it to a network.

## M-Pesa (STK Push)
Set these before `cargo run` (never commit them):
`MPESA_CONSUMER_KEY`, `MPESA_CONSUMER_SECRET`, `MPESA_SHORTCODE`, `MPESA_PASSKEY`, `MPESA_CALLBACK_URL` (an HTTPS address).
Optional: `MPESA_BASE` (default is the sandbox; live is https://api.safaricom.co.ke),
`MPESA_TYPE` (`CustomerBuyGoodsOnline` for a till) with `MPESA_TILL`.
With M-Pesa set up, a phone number is required for M-Pesa sales.

## Many users
Set `BIND=0.0.0.0:8080` to accept other devices, behind an HTTPS reverse proxy (do not expose it directly).
On Linux raise the open file limit first: `ulimit -n 65535`. Run with `cargo run --release` on an SSD,
on one server, and back up `erp.db` with `sqlite3 erp.db ".backup copy.db"`.

## Backups
The server writes a copy to `backend/backups/` at start and every 6 hours, keeping 28
(`BACKUP_DIR`, `BACKUP_HOURS` change this). Copies on the same disk do not survive disk failure:
point `BACKUP_DIR` at another drive or synced folder. To restore: stop the server, then in `backend`
move `erp.db`, `erp.db-wal` and `erp.db-shm` somewhere safe, copy the chosen backup to `erp.db`, and start again.

## Where data is stored
The database is `erp.db` in the folder the server starts in. `DB_PATH` changes this.
Container hosts such as Render discard files on each deploy unless they are on a persistent disk:
attach a disk (for example at `/data`) and set `DB_PATH=/data/erp.db` and `BACKUP_DIR=/data/backups`.
If you already have data, copy it to the disk before changing these settings.

## Login lockout
Five wrong passwords lock that username for 15 minutes, for the address they came from only.
Behind a reverse proxy every request seems to come from the proxy, so set `TRUST_PROXY=1` to use
the address the proxy adds to `X-Forwarded-For`. Never set it if the server can be reached directly.

## Checks
`(cd backend && cargo build) && python3 tests/smoke.py` runs the end-to-end tests. `GET /api/health` is for monitoring.

## Receipt printer and cash drawer
For an ESC/POS network printer set `PRINTER_ADDR=192.168.1.50:9100` and `SHOP_NAME`. Plug the drawer into the printer.
The server connects to the printer, so it must be on the same network.

## Scale labels
Give a weighed product a 7-digit barcode starting with 2 (the first 7 digits your scale prints).
The till reads the next 5 digits as grams. Set the scale to print weight, not price.
