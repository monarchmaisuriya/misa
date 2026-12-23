//! A meeting export reads encrypted recordings and leaves no plain copy behind.

#[path = "support/export_fixture.rs"]
mod export_fixture;

#[tokio::test]
async fn an_export_reads_encrypted_recordings() {
    export_fixture::export_and_check(true).await;
}
