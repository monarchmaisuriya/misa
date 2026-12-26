//! Test-only child protocol. Never echo process identifiers or child output.

use std::io;

pub(crate) fn identity(line: Option<io::Result<String>>, pid:u32) -> Result<(), &'static str> {
    let line = line.ok_or("child closed stdout before identity")?
        .map_err(|_| "child identity read failed")?;
    let reported = line.parse::<u32>().ok().filter(|id| *id > 0 && *id <= i32::MAX as u32)
        .ok_or("child identity malformed")?;
    if reported != pid { return Err("child identity mismatch"); }
    Ok(())
}

pub(crate) fn ready(line: Option<io::Result<String>>) -> Result<(), &'static str> {
    match line.ok_or("child closed stdout before readiness")?
        .map_err(|_| "child readiness read failed")?.as_str() {
        "ready" => Ok(()),
        "policy" => Err("activation policy rejected"),
        "active" => Err("child active"),
        "visible" => Err("visible child window"),
        "hidden" => Err("hidden child window"),
        _ => Err("malformed readiness"),
    }
}

pub(crate) fn exit_reason(status:Option<i32>) -> &'static str {
    match status {
        Some(0) => "clean",
        Some(1) => "identity not acknowledged",
        Some(2) => "policy",
        Some(3) => "active",
        Some(4) => "readiness deadline",
        Some(5) => "visible window",
        Some(6) => "hidden window",
        Some(_) => "other child error",
        None => "terminated by signal",
    }
}

#[test]
fn readiness_and_exit_are_independent_of_identity() {
    assert_eq!(ready(None),Err("child closed stdout before readiness"));
    assert_eq!(ready(Some(Err(io::ErrorKind::BrokenPipe.into()))),Err("child readiness read failed"));
    assert!(ready(Some(Ok("ready".into()))).is_ok());
    for (line,reason) in [("active","child active"),("policy","activation policy rejected"),
        ("visible","visible child window"),("hidden","hidden child window"),("34","malformed readiness")] {
        assert_eq!(ready(Some(Ok(line.into()))),Err(reason));
    }
    let exits:std::collections::HashSet<_> = (0..=7).map(|i| exit_reason(Some(i))).collect();
    assert_eq!(exits.len(),8);
    assert!(!exits.contains(exit_reason(None)));
}

#[test]
fn startup_failures_have_distinct_non_content_reasons() {
    assert_eq!(identity(None,34),Err("child closed stdout before identity"));
    assert_eq!(identity(Some(Err(io::ErrorKind::BrokenPipe.into())),34),Err("child identity read failed"));
    for line in ["", "other", " ", "0", "-1", "123 data"] {
        assert_eq!(identity(Some(Ok(line.into())),34),Err("child identity malformed"));
    }
    assert_eq!(identity(Some(Ok("35".into())),34),Err("child identity mismatch"));
    assert_eq!(identity(Some(Ok("34".into())),34),Ok(()));
}
