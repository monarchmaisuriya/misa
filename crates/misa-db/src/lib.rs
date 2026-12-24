mod data_file;
pub mod sealed;
mod day_reader;
mod encrypt_in_place;
mod db;
mod meaning_index;
mod migration_worker;
mod sqlite_error;
pub mod text_normalizer;
pub mod text_similarity;
mod types;
mod video_db;
pub mod write_queue;

pub use data_file::{
    connect_options, hand_data_key_to, has_data_key, is_plain_database, read_handed_data_key, key_opens_database, set_data_key, with_data_key, write_plain_image, DataKey,
};
pub use encrypt_in_place::{
    decrypt_database, encrypt_plain_database, wait_while_encrypting, DatabaseDecryption, DatabaseEncryption,
    ENCRYPTING_MARKER,
};
pub use day_reader::{CallLine, CallSide, DayMoment, DayMomentKind, DayReader, PicturePlace, RecordedCall};
pub use db::{
    copy_missing_tables, open_with_misa_functions, quick_check, with_misa_connection, run_sql_script, find_matching_a11y_positions, mixed_search_includes_audio, parse_all_text_positions,
    DatabaseManager, DeleteTimeRangeResult, ImmediateTx, NewMeetingTranscriptSegment,
    MEETING_END_REASON_AUTO_END, MEETING_END_REASON_EXPLICIT_STOP, MEETING_END_REASON_SHUTDOWN,
};
pub use meaning_index::{
    MeaningFilter, Moment, NearMoment, PendingMoment, PieceKey, PreparedMoment,
};
pub use migration_worker::{
    create_migration_worker, MigrationCommand, MigrationConfig, MigrationResponse, MigrationStatus,
    MigrationWorker,
};
pub use text_normalizer::{expand_search_query, sanitize_fts5_query};
pub use types::*;
pub use write_queue::{request_write_pause, request_write_resume, SyncTable};
