# Expectation command

Move an expectation along: **Asked** (stored as `pending`) → **Working** →
**Delivered** → **Met**, or **Blocked**.

Delivered and Met are separate steps. The bucket that does the work delivers
it, and the delivery is pinned to that bucket's latest commit, optionally with
the files in that commit that satisfy it. The expectation is only met when
someone in the receiving bucket accepts it. An own goal (an expectation a
bucket holds on itself) is met as soon as it is delivered.

`buckets finalize` delivers the expectations behind the requests it resolves,
so it no longer marks requests from other buckets as met by itself.

## Usage
```bash
buckets expectation list [--bucket <bucket>]
buckets expectation start   <expectation>
buckets expectation deliver <expectation> [--file <path>]...
buckets expectation accept  <expectation>
buckets expectation reopen  <expectation> [--note "what still needs doing"]
buckets expectation block   <expectation> --reason "what is in the way"
```
`exp` is a short alias. `<expectation>` is an id, an id prefix (4+ characters)
or the exact description. `--file` paths are relative to the delivering bucket
and must be in its latest commit (commit first). `reopen` sends a delivery back
(receiver) or withdraws it (producer): it returns to Working and its request
shows up again in the producer's bucket.

Allowed steps:

| From | start | deliver | accept | reopen | block |
| --- | --- | --- | --- | --- | --- |
| pending | ✓ | ✓ | | | ✓ |
| working | ✓ | ✓ | | | ✓ |
| blocked | ✓ | ✓ | | | ✓ |
| delivered | | | ✓ | ✓ | ✓ |
| met | | | | ✓ | |

## JSON
Every step prints the expectation after the change:
```json
{"id": "…", "description": "Brick set", "status": "delivered", "bucket": "engine", "from": "brick",
 "created_by": "sam", "delivered_commit": "…", "delivered_files": ["T_Brick_BaseColor.png"],
 "delivered_by": "mara", "accepted_by": null, "note": null}
```
`list` prints `{"expectations": [...]}` with the same fields.

## Database
Migration V5 adds `bucket_members`, `buckets.kind`, the `working`,
`delivered` and `blocked` states, and the delivery columns on `expectations`
(`created_by`, `delivered_commit_id`, `delivered_files`, `delivered_by`,
`delivered_at`, `accepted_by`, `accepted_at`, `note`, `updated_at`).
Expectations from older versions whose requests were all finalized become
`delivered`.
