use super::*;

#[test]
fn all_models_have_pinned_weights() {
    for name in ["parakeet", "parakeet-v2", "parakeet-v3", "nemotron", "canary", "cohere"] {
        let model = weights(name).unwrap();
        assert!(model.url.starts_with("https://huggingface.co/"));
        assert!(model.size > 0);
        assert_eq!(model.sha.len(), 64);
    }
    assert!(weights("../").is_err());
}

#[test]
fn never_truncates_microphone_tail() {
    for rate in [8000, 16000, 44100, 48000, 96000, 192000] {
        for frames in [0, 21, rate, rate + 211, rate * 3 + 7] {
            let data = vec![0; frames * 4];
            let mut n = 0;
            read_audio(&data[..], rate, |audio| { n += audio.len(); Ok(()) }).unwrap();
            assert_eq!(n, frames * 16000 / rate);
        }
    }
    assert!(read_audio(&[0u8; 7][..], 16000, |_| Ok(())).is_err());
    assert!(read_audio(&f32::NAN.to_le_bytes()[..], 16000, |_| Ok(())).is_err());
}

#[test]
fn invalid_locale_is_not_silently_treated_as_english() {
    assert!(weights("parakeet").unwrap().language("de-DE").is_err());
    assert!(weights("parakeet-v2").unwrap().language("de-DE").is_err());
    assert_eq!(weights("parakeet-v3").unwrap().language("de-DE").unwrap(), "de");
    assert!(weights("parakeet-v3").unwrap().language("hi-IN").is_err());
    assert_eq!(weights("canary").unwrap().language("de-DE").unwrap(), "de");
    assert_eq!(weights("nemotron").unwrap().language("hi-IN").unwrap(), "hi-IN");
}
