#!/usr/bin/env bash
# Restores a backup into a new directory and checks every file in it. What is running stays
# untouched. The README explains how to switch over to the restored data afterwards.
set -euo pipefail
. "$(dirname "$0")/common.sh"

usage() {
	cat <<-END
		Usage: scripts/restore.sh [options] TARGET

		TARGET is a directory that does not exist yet, for example /mnt/cloud/ar3mis-restored.

		  --database FILE   dump to restore, instead of the latest one
		  --files PATH      copy of the files to restore, instead of the latest one. Can also be
		                    a .tar.gz archive of the former backup script
	END
}

dump=$BACKUP_DIR/postgres/latest.sql.gz
files=$BACKUP_DIR/files/latest
target=
while (($# > 0)); do
	case $1 in
	--database) dump=${2:?} && shift 2 ;;
	--files) files=${2:?} && shift 2 ;;
	-h | --help) usage && exit ;;
	-*) usage >&2 && exit 2 ;;
	*) [[ -z $target ]] || { usage >&2 && exit 2; }
		target=$1 && shift ;;
	esac
done
[[ -n $target ]] || { usage >&2 && exit 2; }

[[ -r $dump ]] || die "cannot read $dump"
[[ -r $files ]] || die "cannot read $files"
[[ ! -e $target ]] || die "$target already exists. Nothing is ever restored over existing data."
gzip --test "$dump" || die "$dump is damaged"
target=$(realpath --canonicalize-missing "$target")

compose() {
	AR3MIS_DATA_DIR=$target docker compose --project-directory "$APP_DIR" \
		--project-name "$(setting COMPOSE_PROJECT_NAME ar3mis-cloud)-restore" \
		--file "$APP_DIR/compose.yaml" --file "$APP_DIR/scripts/restore.compose.yaml" "$@"
}
[[ -z $(compose ps --all --quiet) ]] || die "another restore is still running"

echo "Copying $(readlink --canonicalize "$files")"
mkdir -p "$target"/{postgres,files}
if [[ -d $files ]]; then
	cp --archive "$files/." "$target/files/"
else
	tar --extract --gzip --file "$files" --directory "$target/files"
fi

echo "Loading $(readlink --canonicalize "$dump")"
trap 'compose down --timeout 60 >/dev/null 2>&1' EXIT
compose up --detach --wait --quiet-pull db 2>/dev/null || die "PostgreSQL does not start: $(compose logs --tail 5 db)"
query() { # query [OPTION…]: runs what is on standard input
	# shellcheck disable=SC2016
	compose exec -T db sh -c 'exec psql --username="$POSTGRES_USER" --dbname="$POSTGRES_DB" \
		--quiet --single-transaction --set=ON_ERROR_STOP=1 "$@"' - "$@"
}
gzip --decompress --stdout "$dump" | query >/dev/null

echo "Comparing the database with the files"
check=(storage-audit --verify-checksums)
converted=yes
if [[ $(query --tuples-only --no-align <<<"SELECT to_regclass('public.alembic_version')") ]]; then
	# Only looks at everything as long as --apply is missing.
	check=(upgrade-legacy --verify-checksums)
	converted=no
fi
compose run --rm --no-TTY api "${check[@]}" ||
	die "the restored data in $target is not complete, see above"
echo "The restored data is complete and in $target."
[[ $converted == yes ]] ||
	echo "It is from the FastAPI version. See the README for how to convert it after switching over."
