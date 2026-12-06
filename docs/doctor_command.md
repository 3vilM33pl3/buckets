# `buckets doctor`

Checks that Buckets can work here.

```bash
buckets doctor                 # inside a repository: its database; anywhere: the time server
buckets doctor --use-repo      # fail when not inside a repository
buckets doctor --skip-database --skip-ntp
buckets doctor --json
```

- **Repository database**: opens `.buckets/buckets.duckdb` (creating or upgrading it if
  needed), reports its schema version and how many buckets, commits and expectations it
  holds. Outside a repository this check is skipped.
- **Time server**: sends one SNTP request to the configured server (`pool.ntp.org` unless
  set otherwise in `~/.buckets_config.toml` or the repository's `.buckets/config`).

The command exits with an error when a check fails. `--json` prints the results as one
JSON object with a `tests` map and a `summary`.
