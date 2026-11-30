# Finalize command

Resolve active pebbles in a bucket, which delivers the expectations behind
them (see the Expectations section below).

## Usage
```bash
buckets finalize [<bucket>]                          # pick from a menu
buckets finalize [<bucket>] --all                    # resolve every active pebble
buckets finalize [<bucket>] --pebble <id or description> [--pebble ...]
```
Without `<bucket>`, the bucket in the current directory is used.

## Scripts and agents
The menu needs a terminal. Without one (CI, scripts, agents), `finalize` fails
with `No terminal to prompt on. Use --all or --pebble <id or description>.`
instead of hanging. `--pebble` matches a pebble's id or its exact description,
can be repeated, and fails if nothing matches.

## JSON
With `--json`, one document is printed once all pebbles are resolved:
```json
{"resolved": [{"id": "…", "description": "…"}]}
```
`resolved` is empty when there was nothing to resolve.

## Expectations
Resolving a request delivers the expectation behind it, pinned to the
bucket's latest commit (see [expectation](expectation.md)). A request from
another bucket becomes `delivered` and is met when that bucket accepts it; an
own goal becomes `met` straight away.
