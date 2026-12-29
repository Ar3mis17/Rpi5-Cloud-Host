#!/usr/bin/env bash
# The build command for Vercel, see vercel.json. It installs the versions of Rust and of the
# tools that the project needs. Compiling the tools takes most of the time. After that they are
# in node_modules/.cache, because Vercel keeps every directory named node_modules. It does not
# always find them again, and then they are compiled once more.
#
# On your own computer, use "trunk build --release" instead, see the README.
set -euo pipefail
cd "$(dirname "$0")"

# Optional: where the server is, for example https://cloud.example.com. With it, the address of
# Vercel leads to the server, see boot.js. Checked first, because everything else takes minutes.
server=${AR3MIS_SERVER_URL:-}
server=${server%/}
server=${server,,}
if [[ -n $server && (! $server =~ ^https://[a-z0-9.-]+(:[0-9]+)?$ || $server =~ \.vercel\.app(:|$)) ]]; then
	echo "AR3MIS_SERVER_URL is not the address of a server, such as https://cloud.example.com or https://pi.tail1234.ts.net:8443" >&2
	exit 1
fi

TRUNK=0.22.3
WASM_BINDGEN=0.2.130 # has to be the version in Cargo.lock

# Only the finished tools are kept. The rest has several gigabytes, too much for a cache.
tools=$PWD/node_modules/.cache/ar3mis
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export CARGO_HOME=$work/cargo RUSTUP_HOME=$work/rustup CARGO_TARGET_DIR=$work/target
export PATH=$tools/bin:$CARGO_HOME/bin:$PATH CARGO_NET_RETRY=5

curl --proto '=https' --tlsv1.2 --silent --show-error --fail --retry 5 --output "$work/rustup-init" \
	"https://static.rust-lang.org/rustup/dist/$(uname -m)-unknown-linux-gnu/rustup-init"
chmod +x "$work/rustup-init"
# Vercel's computers have another version of Rust, and HOME is not the home directory of the
# user. The installer reports both as errors, although they do not matter here.
RUSTUP_INIT_SKIP_PATH_CHECK=yes RUSTUP_INIT_SKIP_SUDO_CHECK=yes \
	"$work/rustup-init" -y --quiet --no-modify-path --profile minimal --default-toolchain none > /dev/null
# The version in rust-toolchain.toml.
rustup toolchain install

# Does nothing if they are there already. The settings make compiling them much faster.
(
	export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_OPT_LEVEL=1
	cargo install --root "$tools" --locked --no-default-features --features rustls "trunk@$TRUNK"
	cargo install --root "$tools" --locked "wasm-bindgen-cli@$WASM_BINDGEN"
)

trunk build --release
rm -f dist/.trunk-lock

if [[ -n $server ]]; then
	meta="<meta name=\"server\" content=\"$server\">"
	sed -i "s|<head>|&$meta|" dist/index.html
	grep -qF "$meta" dist/index.html || { echo "The address of the server is not in dist/index.html" >&2; exit 1; }
	echo "The address of Vercel leads to $server"
fi
