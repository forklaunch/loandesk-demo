#!/bin/sh
# Rolls a LoanDesk environment back to an earlier release (docs/runbooks/rollback.md).
#
#   sh scripts/rollback.sh <deployment-id> <target-release-id> <target-git-ref> [--data-restored] [--dry-run]
#
#   deployment-id      the environment's deployment (`forklaunch deploy list`)
#   target-release-id  the platform release to go back to (`forklaunch release list`)
#   target-git-ref     the tag or commit that release was built from
#
# A rollback redeploys the earlier images against the current database. That is
# safe only when every migration since the target only added things (tables,
# columns, indexes): the earlier release ignores them. If one changed or removed
# data or columns, the earlier release cannot run on that schema, and the
# database has to be restored from the backup taken before the release first
# (docs/runbooks/backup-restore.md). This script checks which case it is and
# refuses the second unless --data-restored says the restore was done.
#
#   sh scripts/rollback.sh --classify <migration.sql>   prints `additive` or `contract`
set -eu

classify() {
  # Comments removed, upper-cased; anything that rewrites or removes is a contract step.
  if sed 's/--.*$//' "$1" | tr '[:lower:]' '[:upper:]' \
    | grep -Eq '(DROP[[:space:]]+(COLUMN|TABLE|CONSTRAINT|INDEX)|RENAME|ALTER[[:space:]]+COLUMN[^;]*TYPE|SET[[:space:]]+NOT[[:space:]]+NULL|(^|[^A-Z_])UPDATE[[:space:]]|(^|[^A-Z_])DELETE[[:space:]]+FROM|TRUNCATE)'; then
    echo contract
  else
    echo additive
  fi
}

if [ "${1:-}" = "--classify" ]; then
  [ -f "${2:-}" ] || { echo "usage: rollback.sh --classify <migration.sql>" >&2; exit 2; }
  classify "$2"
  exit 0
fi

[ $# -ge 3 ] || { sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
deployment="$1"; target_release="$2"; target_ref="$3"; shift 3
restored=false; dry_run=false
for flag in "$@"; do
  case "$flag" in
    --data-restored) restored=true ;;
    --dry-run) dry_run=true ;;
    *) echo "unknown flag: $flag" >&2; exit 2 ;;
  esac
done

root="$(cd "$(dirname "$0")/.." && pwd)"
git -C "$root" rev-parse --verify --quiet "$target_ref^{commit}" >/dev/null \
  || { echo "unknown git ref: $target_ref" >&2; exit 2; }

contract=""
for file in $(git -C "$root" diff --name-only --diff-filter=A "$target_ref" HEAD -- src/api/migrations | grep '\.sql$' || true); do
  kind="$(classify "$root/$file")"
  echo "$kind  $file"
  [ "$kind" = additive ] || contract="$contract $file"
done

if [ -n "$contract" ] && [ "$restored" != true ]; then
  echo "refused: these migrations changed or removed data or columns since $target_ref:$contract" >&2
  echo "restore the database from the backup taken before them (docs/runbooks/backup-restore.md)," >&2
  echo "then run this again with --data-restored" >&2
  exit 1
fi

command="forklaunch deploy rollback --deployment $deployment --target-release $target_release --reason rollback-to-$target_ref"
if [ "$dry_run" = true ]; then
  echo "would run: $command"
else
  echo "running: $command"
  $command
fi
