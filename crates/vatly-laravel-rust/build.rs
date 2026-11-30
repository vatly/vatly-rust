fn main() {
    // `db::migrations!` embeds the directory; rebuild when a migration is added or removed.
    println!("cargo::rerun-if-changed=database/migrations");
}
