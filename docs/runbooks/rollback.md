# Runbook: roll back

Use `scripts/rollback.sh`. It checks whether the earlier release can run on the current database,
then asks the platform to redeploy it:

```sh
sh scripts/rollback.sh <deployment-id> <target-release-id> <target-git-ref> --dry-run   # check only
sh scripts/rollback.sh <deployment-id> <target-release-id> <target-git-ref>             # roll back
```

`deployment-id` and `target-release-id` come from `forklaunch deploy list` and
`forklaunch release list`; `target-git-ref` is the tag or commit the target release was built from.

**No migration since the target, or only additive ones** (new tables, columns, indexes): the
script redeploys the earlier release (`forklaunch deploy rollback`). The API and worker drain for
up to 40 s; sessions survive. The earlier release ignores what was added.

**A migration since the target changed or removed data or columns** (for example
`0002_forklaunch.sql`, which re-encrypts fields, or `0019_drop_legacy_plaintext_columns.sql`): the
script refuses. Stop the API and worker, restore the backup taken before the release
(`backup-restore.md`), then run the script again with `--data-restored`. Work done since the backup
is lost: say so before deciding.

How the script decides is tested: `there_is_a_defined_way_to_roll_back`
(`src/api/__test__/controls.rs`) runs its classifier over every migration.

Migrations are never edited after they are applied; a mistake is fixed with a new migration.
There are no automatic down-migrations.
