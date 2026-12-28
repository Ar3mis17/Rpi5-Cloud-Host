//! A class that is missing in the stylesheet is not an error anywhere else, only an
//! unusable page. This compares the classes used in the views with the ones defined.

use std::{collections::BTreeSet, fs, path::Path};

#[test]
fn views_and_stylesheet_agree() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut views = String::new();
    read_sources(&root.join("src"), &mut views);
    views.push_str(&fs::read_to_string(root.join("index.html")).unwrap());

    let used = used_classes(&views);
    let defined = defined_classes(&fs::read_to_string(root.join("styles.css")).unwrap());
    assert!(
        used.contains("button") && defined.contains("button"),
        "nothing was found"
    );

    let missing: Vec<_> = used.difference(&defined).collect();
    assert!(
        missing.is_empty(),
        "used in a view, but not in styles.css: {missing:?}"
    );
    let unused: Vec<_> = defined.difference(&used).collect();
    assert!(
        unused.is_empty(),
        "in styles.css, but not used in any view: {unused:?}"
    );
}

fn read_sources(directory: &Path, sources: &mut String) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            read_sources(&path, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            sources.push_str(&fs::read_to_string(path).unwrap());
        }
    }
}

/// From `class="a b"` and `class:a=condition`. A class has to be written like that to be
/// found, so this also keeps names from being put together at runtime.
fn used_classes(source: &str) -> BTreeSet<String> {
    let mut classes = BTreeSet::new();
    for part in source.split("class=\"").skip(1) {
        let value = part.split('"').next().unwrap();
        classes.extend(value.split_whitespace().map(String::from));
    }
    for part in source.split("class:").skip(1) {
        classes.insert(part.split('=').next().unwrap().to_string());
    }
    classes
}

fn defined_classes(css: &str) -> BTreeSet<String> {
    let mut classes = BTreeSet::new();
    // Selectors are what comes before a brace. Comments contain neither.
    for selector in css
        .split('{')
        .map(|part| part.rsplit(['}', ';', '/']).next().unwrap())
    {
        for part in selector.split('.').skip(1) {
            let name: String = part
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            if name.starts_with(|c: char| c.is_ascii_alphabetic()) {
                classes.insert(name);
            }
        }
    }
    classes
}
