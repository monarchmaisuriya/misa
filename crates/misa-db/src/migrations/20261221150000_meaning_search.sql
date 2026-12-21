-- Search by meaning. Each distinct piece of text has one vector; links say
-- which moments hold it. A moment is a screen (frames) or a 30-second clip of
-- a call (audio_chunks, all its transcripts together). No text is stored here.

CREATE TABLE meaning_pieces (
    id        INTEGER PRIMARY KEY,
    piece_key BLOB NOT NULL UNIQUE,
    vector    BLOB NOT NULL
);

CREATE TABLE frame_meaning_pieces (
    frame_id INTEGER NOT NULL,
    piece_id INTEGER NOT NULL,
    PRIMARY KEY (frame_id, piece_id)
) WITHOUT ROWID;
CREATE INDEX idx_frame_meaning_pieces_piece ON frame_meaning_pieces(piece_id);

CREATE TABLE audio_meaning_pieces (
    audio_chunk_id INTEGER NOT NULL,
    piece_id       INTEGER NOT NULL,
    PRIMARY KEY (audio_chunk_id, piece_id)
) WITHOUT ROWID;
CREATE INDEX idx_audio_meaning_pieces_piece ON audio_meaning_pieces(piece_id);

-- Moments whose vectors are missing or out of date. A higher id is newer.
CREATE TABLE meaning_pending (
    id        INTEGER PRIMARY KEY,
    kind      TEXT NOT NULL CHECK (kind IN ('screen', 'audio')),
    moment_id INTEGER NOT NULL,
    UNIQUE (kind, moment_id)
);

-- New or changed text waits to be prepared.
CREATE TRIGGER frames_meaning_insert AFTER INSERT ON frames
WHEN NEW.full_text IS NOT NULL AND NEW.full_text != ''
BEGIN
    INSERT OR IGNORE INTO meaning_pending (kind, moment_id) VALUES ('screen', NEW.id);
END;

CREATE TRIGGER frames_meaning_update AFTER UPDATE OF full_text ON frames
WHEN NEW.full_text IS NOT OLD.full_text
BEGIN
    INSERT OR IGNORE INTO meaning_pending (kind, moment_id) VALUES ('screen', NEW.id);
END;

CREATE TRIGGER audio_transcriptions_meaning_insert AFTER INSERT ON audio_transcriptions
BEGIN
    INSERT OR IGNORE INTO meaning_pending (kind, moment_id) VALUES ('audio', NEW.audio_chunk_id);
END;

CREATE TRIGGER audio_transcriptions_meaning_update
AFTER UPDATE OF transcription ON audio_transcriptions
WHEN NEW.transcription IS NOT OLD.transcription
BEGIN
    INSERT OR IGNORE INTO meaning_pending (kind, moment_id) VALUES ('audio', NEW.audio_chunk_id);
END;

-- A deleted moment leaves nothing behind.
CREATE TRIGGER frames_meaning_delete AFTER DELETE ON frames
BEGIN
    DELETE FROM frame_meaning_pieces WHERE frame_id = OLD.id;
    DELETE FROM meaning_pending WHERE kind = 'screen' AND moment_id = OLD.id;
END;

CREATE TRIGGER audio_transcriptions_meaning_delete_some AFTER DELETE ON audio_transcriptions
WHEN EXISTS (SELECT 1 FROM audio_transcriptions WHERE audio_chunk_id = OLD.audio_chunk_id)
BEGIN
    INSERT OR IGNORE INTO meaning_pending (kind, moment_id) VALUES ('audio', OLD.audio_chunk_id);
END;

CREATE TRIGGER audio_transcriptions_meaning_delete_last AFTER DELETE ON audio_transcriptions
WHEN NOT EXISTS (SELECT 1 FROM audio_transcriptions WHERE audio_chunk_id = OLD.audio_chunk_id)
BEGIN
    DELETE FROM audio_meaning_pieces WHERE audio_chunk_id = OLD.audio_chunk_id;
    DELETE FROM meaning_pending WHERE kind = 'audio' AND moment_id = OLD.audio_chunk_id;
END;

-- A piece goes with the last moment that holds it.
CREATE TRIGGER frame_meaning_pieces_delete AFTER DELETE ON frame_meaning_pieces
WHEN NOT EXISTS (SELECT 1 FROM frame_meaning_pieces WHERE piece_id = OLD.piece_id)
 AND NOT EXISTS (SELECT 1 FROM audio_meaning_pieces WHERE piece_id = OLD.piece_id)
BEGIN
    DELETE FROM meaning_pieces WHERE id = OLD.piece_id;
END;

CREATE TRIGGER audio_meaning_pieces_delete AFTER DELETE ON audio_meaning_pieces
WHEN NOT EXISTS (SELECT 1 FROM frame_meaning_pieces WHERE piece_id = OLD.piece_id)
 AND NOT EXISTS (SELECT 1 FROM audio_meaning_pieces WHERE piece_id = OLD.piece_id)
BEGIN
    DELETE FROM meaning_pieces WHERE id = OLD.piece_id;
END;

-- Everything recorded before this migration waits too, oldest first.
INSERT INTO meaning_pending (kind, moment_id)
SELECT kind, moment_id FROM (
    SELECT 'screen' AS kind, id AS moment_id, timestamp
    FROM frames WHERE full_text IS NOT NULL AND full_text != ''
    UNION ALL
    SELECT 'audio', audio_chunk_id, MAX(timestamp)
    FROM audio_transcriptions GROUP BY audio_chunk_id
) ORDER BY timestamp;
