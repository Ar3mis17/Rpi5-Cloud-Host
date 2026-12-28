#!/usr/bin/env bash
# A complete backup. ar3mis-backup.timer runs it every night, by hand it is:
#   sudo scripts/backup-all.sh
set -euo pipefail
. "$(dirname "$0")/common.sh"

require_backup_dir
exec 9>"$BACKUP_DIR/.lock"
flock --nonblock 9 || die "another backup is still running"

# The database first: a file that is added in the meantime is only one too many, while the
# other way round the database would list a file that is not in the backup.
status=0
"$APP_DIR/scripts/backup-postgres.sh" || status=1
"$APP_DIR/scripts/backup-files.sh" || status=1
((status == 0)) && echo "The backup is complete." || echo "The backup FAILED." >&2
exit $status
