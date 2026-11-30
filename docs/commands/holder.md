# Holder command

Put buckets in other buckets. A bucket can sit in several buckets at once, so
membership is a semilattice (as in Christopher Alexander's "A City is Not a
Tree"), not a folder tree: `brick` can be in `texturing` (a discipline) and in
`Island Market` and `Lock 12` (places) at the same time. Holders can hold
holders (`Act 1` holds `Island Market` and `Lock 12`).

Membership only lives in the database. Folders on disk stay where they are, and
a holding bucket is an ordinary bucket that can also have files and
expectations of its own.

## Usage
```bash
buckets holder add <holder> <member>...      # put buckets in a holder
buckets holder remove <holder> <member>...   # take them out
buckets holder kind <holder> <kind>          # discipline, place, ... ("none" clears it)
buckets holder list                          # what each bucket holds and is in
buckets create <name> --in <holder> [--in <holder>...] [--kind <kind>]
```
Buckets are named by name or id. Names are looked up in the current repository
first, since one database can serve several repositories.

A cycle is refused: if `Act 1` holds `Island Market`, `Island Market` cannot
hold `Act 1`, directly or through other buckets. A bucket cannot hold itself.

The kind is free text, lowercased. The desktop app offers one "Group by" lens
per kind, and uses the kinds to lay out the expectation map (holders of one
kind become columns, of another kind rows).

## JSON
```json
{"holder": "texturing", "added": ["brick"]}
{"holder": "texturing", "removed": ["brick"]}
{"bucket": "texturing", "kind": "discipline"}
{"buckets": [{"id": "…", "name": "brick", "kind": null, "holds": [], "held_by": ["texturing", "Island Market"]}]}
```
