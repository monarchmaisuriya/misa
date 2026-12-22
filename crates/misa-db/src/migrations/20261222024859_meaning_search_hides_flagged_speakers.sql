-- Search by meaning reads a clip's lines the way word search shows them: a
-- line whose speaker is flagged as a hallucination is left out. A change to
-- either makes the clip wait to be prepared again.

CREATE TRIGGER speakers_meaning_hallucination AFTER UPDATE OF hallucination ON speakers
WHEN NEW.hallucination IS NOT OLD.hallucination
BEGIN
    INSERT OR IGNORE INTO meaning_pending (kind, moment_id)
    SELECT DISTINCT 'audio', audio_chunk_id FROM audio_transcriptions WHERE speaker_id = NEW.id;
END;

CREATE TRIGGER audio_transcriptions_meaning_speaker
AFTER UPDATE OF speaker_id ON audio_transcriptions
WHEN NEW.speaker_id IS NOT OLD.speaker_id
BEGIN
    INSERT OR IGNORE INTO meaning_pending (kind, moment_id) VALUES ('audio', NEW.audio_chunk_id);
END;

-- Clips prepared before this change may hold lines that are now left out.
INSERT OR IGNORE INTO meaning_pending (kind, moment_id)
SELECT DISTINCT 'audio', t.audio_chunk_id
FROM audio_transcriptions t JOIN speakers s ON s.id = t.speaker_id
WHERE s.hallucination IS NOT 0;
