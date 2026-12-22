# 0023. WAL shares the data volume of an instance

Status: accepted
Date: 2026-12-22

## Context
The CloudNativePG `Cluster` the operator writes for an instance has one volume, for data and WAL together. When archiving fails, Postgres keeps every segment it could not ship, and nothing limits how many. `archive_timeout` closes a 16 MiB segment every 5 minutes, even on a nearly idle database, so the volume fills and Postgres stops. On staging a 5 GiB volume took about 25 hours (#126).

CloudNativePG can put WAL on a volume of its own (`walStorage`). The question is whether that contains an archiving failure.

It does not. Postgres stops when it cannot write WAL, whichever volume is full. Measured on PostgreSQL 17 with small volumes:

| Volumes | What fails | Result |
| --- | --- | --- |
| one of 600 MB | archiving | stops after 34 segments |
| one of 400 MB | archiving | stops after 21 segments |
| 400 MB data and 200 MB WAL | archiving | stops after 11 segments |
| one of 400 MB | nothing, data fills it | the server stops |
| 400 MB data and 200 MB WAL | nothing, data fills its volume | inserts are refused, the server stays up and answers reads |

## Decision
The operator does not set `walStorage`. An archiving failure is handled by the `deployment.archiving_failing` signal, which opens after 15 minutes, and by a person repairing the archive or growing the volume before it is full.

An idle database has about this long from the first failed segment, counting 90 MiB of data. A busy one has less.

| Volume | Time until full |
| --- | --- |
| 1 GiB | 4 h 30 |
| 5 GiB | 25 h |
| 10 GiB | 2 days |

## Alternatives rejected
- `walStorage` beside the current volume: the stop still comes, at the size of the WAL volume. The same GiB added to the single volume give more time, because WAL can use all of the free space.
- Dropping segments, or reporting them as archived, past a threshold: the database stays up, but point-in-time recovery has a hole until the next base backup. That trades a customer's recovery for uptime and needs a decision of its own.

## Consequences
- Gains: one volume per database instance to pay for, grow and restore, and no restart of the running databases.
- Costs: a database whose data fills the volume stops, where a separate WAL volume would leave it readable.
- What becomes harder: nothing for later. CloudNativePG accepts `walStorage` on an existing cluster, but refuses to remove it. Filling up with data is the reason to come back to this.
