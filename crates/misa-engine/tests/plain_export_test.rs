//! A meeting export still reads plain recordings made before encryption.

#[path = "support/export_fixture.rs"]
mod export_fixture;

#[tokio::test]
async fn an_export_reads_plain_recordings() {
    export_fixture::export_and_check(false).await;
}
