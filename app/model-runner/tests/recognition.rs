use std::{fs, process::{Command, Stdio}, io::Write};

#[test]
#[ignore = "requires six verified local models and synthetic 16 kHz mono f32le weekly report fixture"]
fn short_and_long_recordings_produce_one_complete_result() {
    let speech = fs::read(std::env::var("MISA_TEST_SPEECH").unwrap()).unwrap();
    let silence = vec![0; 16000 * 4];
    let repeated = [speech.as_slice(), silence.as_slice()].concat().repeat(5);
    for kind in ["parakeet", "parakeet-v2", "parakeet-v3", "nemotron", "canary", "cohere"] {
        for (audio, count) in [(&speech, 1), (&silence, 0), (&repeated, 5)] {
            let mut child = Command::new(env!("CARGO_BIN_EXE_misa-model"))
                .args([kind, "en-US", "stream", "16000"])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut input = child.stdin.take().unwrap();
            let result = std::thread::scope(|scope| {
                scope.spawn(move || input.write_all(audio).unwrap());
                child.wait_with_output().unwrap()
            });
            assert!(result.status.success(), "{kind} exited with {}", result.status);
            let lines: Vec<serde_json::Value> = String::from_utf8(result.stdout).unwrap().lines()
                .map(|line| serde_json::from_str(line).unwrap()).collect();
            assert_eq!(lines.iter().filter(|v| v["final"].is_string()).count(), 1);
            let text = lines.last().unwrap()["final"].as_str().unwrap().to_lowercase();
            assert_eq!(text.matches("weekly report").count(), count, "{kind} returned {text}");
            if count == 0 { assert!(text.is_empty()); }
            if count == 5 { assert!(lines.iter().any(|v| v["partial"].is_string())); }
        }
    }
}
