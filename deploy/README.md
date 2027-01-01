# Install on Ubuntu
1. Install Rust 1.85+, Node 20+, Caddy and rclone. Copy the project to `/opt/supermarket-erp`.
2. `cd frontend && npm install && npm run build`, then `cd ../backend && cargo build --release`.
3. `sudo useradd -r -m erp && sudo chown -R erp /opt/supermarket-erp`
4. Create `/etc/supermarket-erp.env` (mode 600) with `ADMIN_PASSWORD=...`, `TRUST_PROXY=1` and any M-Pesa settings.
5. Copy the `.service` file to `/etc/systemd/system/`, then `sudo systemctl enable --now supermarket-erp`.
6. Copy the `Caddyfile` to `/etc/caddy/` with your domain, then `sudo systemctl reload caddy`.
7. Set up the off-site copy as described in `offsite-backup.sh`.
