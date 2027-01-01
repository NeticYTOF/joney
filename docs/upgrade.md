# Upgrade: what happens to a store written by an older build

The one dataset none of the tests touch is the store on his laptop, with his messages in it. This is
what happens to it on the first start after a schema change.

## The rule

`Store::open` runs `init`, and `init` is additive. Nothing in it drops a table, rewrites a table, or
deletes a row. A schema change is one of three things:

1. **A new table.** `CREATE TABLE IF NOT EXISTS` creates it on an old store and does nothing on a
   current one.
2. **A new column on an existing table.** `CREATE TABLE IF NOT EXISTS` will *not* add it - the table
   already exists, so the statement is a no-op and the column is simply absent. Every column added
   after a table first shipped is listed in `ADDED_COLUMNS` and added by `migrate`, one `ALTER TABLE
   ... ADD COLUMN` at a time, with a default so the rows already there get a value.
3. **A new index.** `CREATE INDEX IF NOT EXISTS`, built on first open.

`migrate` is idempotent: it asks `pragma_table_info` whether each column is there and skips the ones
that are. So it runs on every open and does nothing on a current store, and a store that skipped two
versions is brought up in one pass rather than needing each step in order.

## What it says when it does something

A store that changed shape at startup logs one line with the columns it added, at `info`. A store that
is already current logs nothing. If a column cannot be added - the one case that is a real failure -
the open fails with the error rather than half-working: a daemon whose store is missing a column would
fail on the first read that names it, and a clear failure at startup is worth more than a mystery an
hour later.

## The one store that is not upgraded

A store written before rows were scoped to an account has a `chats` table with no `account` column.
That cannot be added additively in a way that keeps the rows meaningful - every row would need the
right account, and there is nothing to derive it from. `keep_an_old_store_aside` renames that file to
`<path>.before-accounts` and lets a new store be created, and says so in a warning. Nothing is
deleted: the old file is still there, and the line names it.

## The cost

A store opened for the first time after an index is added builds that index, which on a real history
is a pause at startup: a scan once, rather than a scan forever. Three indexes arrived together at the
end of 1 January (`docs/indexes.md`), so the first start after that build is the slow one.

## The test

`an_older_store_opens_gains_what_it_is_missing_and_keeps_its_rows` in `store.rs` builds a store with
the tables as they were several columns ago and no indexes, writes a chat and a message into it, then
opens it with `Store::open` and checks three things:

- the columns that did not exist are there afterwards,
- the chat and the message written before the upgrade still read back, with an added column showing
  its default rather than failing the query,
- the indexes are built on the old tables.

That is the whole upgrade path in one test. It does not prove a real history upgrades in reasonable
time - only his laptop can show that - but it proves nothing is lost and nothing is left missing.
