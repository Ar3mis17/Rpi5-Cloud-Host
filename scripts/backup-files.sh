#!/usr/bin/env bash
# Copies the stored files to a new directory in files/ in the backup directory. What is
# already in the copy before that one is not copied again but shared with it, so every
# directory is complete, but only new files take space. They are kept for
# AR3MIS_BACKUP_FILES_DAYS days, 14 unless set.
set -euo pipefail
. "$(dirname "$0")/common.sh"

# Free space that has to remain, because the database may be on the same disk.
readonly RESERVE_MB=2048

command -v rsync >/dev/null || die "rsync is missing. Install it with: sudo apt install rsync"
source=$DATA_DIR/files
[[ -d $source ]] || die "$source does not exist. Is the disk mounted?"
require_backup_dir
umask 077
directory=$BACKUP_DIR/files
copy=$directory/$(date +%Y%m%d_%H%M%S)
mkdir -p "$directory"
trap 'rm -rf "$copy.partial"' EXIT

# Unfinished uploads are not worth a backup. After a restore they start again.
options=(--archive --exclude=/.uploads/)
if [[ -d $directory/latest ]]; then
	options+=(--link-dest="$(readlink --canonicalize "$directory/latest")")
fi

new_bytes=$(rsync "${options[@]}" --dry-run --stats --no-human-readable "$source/" "$copy.partial/" |
	sed -n 's/^Total transferred file size: \([0-9]*\).*/\1/p')
free_mb=$(df --output=avail --block-size=1M "$directory" | tail -n 1)
if ((new_bytes / 1048576 + RESERVE_MB > free_mb)); then
	die "$((new_bytes / 1048576)) MB of new files do not fit: only $((free_mb)) MB are free in $directory"
fi

rsync "${options[@]}" "$source/" "$copy.partial/"
sync --file-system "$directory"
mv "$copy.partial" "$copy"
ln -sfn "$(basename "$copy")" "$directory/latest"
echo "Files: $copy ($((new_bytes / 1048576)) MB new)"
if [[ $(stat --format=%d "$source") == "$(stat --format=%d "$directory")" ]]; then
	echo "Note: this copy is on the same disk as the files, so it is lost together with them." \
		"Set AR3MIS_BACKUP_DIR to a directory on another disk."
fi

oldest=$(date --date="-$(setting AR3MIS_BACKUP_FILES_DAYS 14) days" +%Y%m%d_%H%M%S)
for old in "$directory"/*; do
	name=$(basename "$old")
	if [[ $name =~ ^[0-9]{8}_[0-9]{6}$ && $name < $oldest && $old != "$copy" ]]; then
		rm -rf "$old"
	fi
done
