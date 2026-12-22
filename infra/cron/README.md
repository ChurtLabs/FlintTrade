# Cron Jobs

Broker session refresh is managed by the native gateway lifecycle.

This directory ships no crontab. These are suggested schedules for scripts you
add yourself:

| Job | Script | Schedule | Purpose |
|-----|--------|----------|---------|
| health-check | `infra/scripts/health-check.sh` | Every 5 min | Ping FlintTrade backend health |
| ddns-watcher | `infra/scripts/ddns-update.sh` | Every 15 min | Update dynamic DNS if IP changes. Needs `DDNS_HOSTNAME` and `DDNS_PROVIDER`. |

Do not schedule `infra/backup/backup.sh`. It stops with
`coordinated_restore_unavailable`; use the CLI in
[Backup and Restore](../../docs/setup/backup.md). `infra/install/install-native.sh`
still adds a daily 02:00 entry for it, which fails on every run.
