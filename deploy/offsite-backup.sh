#!/bin/sh
# Copies backups off this machine. Set up once with `rclone config` (remote named "offsite").
# Cron for user erp: 30 * * * * /opt/supermarket-erp/deploy/offsite-backup.sh
exec rclone copy /opt/supermarket-erp/backend/backups offsite:supermarket-erp
