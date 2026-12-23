// `sqlx::migrate!` copies src/migrations into the binary at compile time, and
// Cargo does not rebuild when a file is only added to that folder. This line
// makes a new migration always reach the build.
fn main() {
    println!("cargo:rerun-if-changed=src/migrations");
}
