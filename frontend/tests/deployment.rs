//! Some versions and rules have to be written down in more than one file, because Cargo,
//! Trunk, Docker, Caddy and Vercel each read their own. This finds the forgotten ones.

use serde_json::Value;
use std::{fs, path::Path};

fn read(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    fs::read_to_string(root.join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// The text between `before` and `after`, wherever `before` occurs.
fn all_between<'a>(text: &'a str, before: &str, after: &[char]) -> Vec<&'a str> {
    text.split(before)
        .skip(1)
        .map(|rest| rest.split(after).next().unwrap_or_default())
        .collect()
}

#[track_caller]
fn between<'a>(text: &'a str, before: &str, after: &[char]) -> &'a str {
    let found = all_between(text, before, after);
    assert_eq!(found.len(), 1, "{before:?} was found {found:?}");
    found[0]
}

const END: [char; 3] = [' ', '"', '\n'];

#[test]
fn every_build_uses_the_same_rust() {
    let version = read("rust-toolchain.toml");
    let version = between(&version, "channel = \"", &END);
    for file in ["docker/api.Dockerfile", "docker/web.Dockerfile"] {
        assert_eq!(
            all_between(&read(file), "FROM rust:", &['-']),
            [version],
            "{file}"
        );
    }
}

#[test]
fn every_build_uses_the_same_tools() {
    let (docker, vercel) = (
        read("docker/web.Dockerfile"),
        read("frontend/vercel-build.sh"),
    );

    // wasm-bindgen refuses to work with a program that was compiled with another version.
    let lock = read("Cargo.lock");
    let locked = between(&lock, "name = \"wasm-bindgen\"\nversion = \"", &END);
    let trunk = read("frontend/Trunk.toml");
    assert_eq!(between(&trunk, "wasm_bindgen = \"", &END), locked);
    assert_eq!(between(&docker, "wasm-bindgen-cli@", &END), locked);
    assert_eq!(between(&vercel, "\nWASM_BINDGEN=", &END), locked);

    let version = between(&docker, " trunk@", &END);
    assert_eq!(between(&vercel, "\nTRUNK=", &END), version);
    let accepted = between(&trunk, "trunk-version = \"", &END);
    assert!(version.starts_with(accepted), "{version} is not {accepted}");
}

#[test]
fn caddy_and_vercel_send_the_same_headers() {
    let caddy = read("caddy/config/app.caddy");
    let vercel: Value = serde_json::from_str(&read("frontend/vercel.json")).unwrap();
    let mut compared = 0;
    for rule in vercel["headers"].as_array().unwrap() {
        for header in rule["headers"].as_array().unwrap() {
            let (name, value) = (
                header["key"].as_str().unwrap(),
                header["value"].as_str().unwrap(),
            );
            let quoted = format!("{name} \"{value}\"\n");
            let plain = format!("{name} {value}\n");
            assert!(
                caddy.contains(&quoted) || caddy.contains(&plain),
                "app.caddy does not have {quoted}"
            );
            compared += 1;
        }
    }
    assert_eq!(compared, 5);
}

/// The browser sends them to where the manifest says. sw.js has to know that address, and the
/// web servers do as well, for browsers that have lost sw.js.
#[test]
fn shared_files_are_expected_where_they_arrive() {
    let manifest: Value = serde_json::from_str(&read("frontend/manifest.json")).unwrap();
    let target = &manifest["share_target"];
    let action = target["action"].as_str().unwrap();
    let field = target["params"]["files"][0]["name"].as_str().unwrap();

    let worker = read("frontend/sw.js");
    assert_eq!(between(&worker, "const RECEIVE = \"", &END), action);
    assert_eq!(between(&worker, "form.getAll(\"", &END), field);
    let app = between(&worker, "const APP_WITH_FILES = \"", &END);
    let device = read("frontend/src/device.rs");
    let marker = between(&device, "const WITH_FILES: &str = \"", &END);
    assert!(app.ends_with(marker), "{app} does not end with {marker}");

    let vercel: Value = serde_json::from_str(&read("frontend/vercel.json")).unwrap();
    let redirect = &vercel["redirects"][0];
    assert_eq!(redirect["source"], action);
    assert_eq!(redirect["destination"], app);
    let redirect = format!("redir {action} {app} {}\n", redirect["statusCode"]);
    assert!(
        read("caddy/config/app.caddy").contains(&redirect),
        "app.caddy does not have {redirect}"
    );
}
