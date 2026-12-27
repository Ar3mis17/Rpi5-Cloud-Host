fn main() {
    // `sqlx::migrate!` embeds these files. Without this, adding one would not cause a rebuild.
    println!("cargo:rerun-if-changed=migrations");
}
