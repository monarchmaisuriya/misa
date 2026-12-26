#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_approval_for_exact_current_proposal() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert!(gate.authorize("click", true, true, now).is_err());
        assert_eq!(gate.authorize("click", true, false, now).unwrap_err(), "confirmation_required");
        assert!(gate.authorize("different", true, true, now).is_err());
        assert!(gate.authorize("click", true, true, now).is_err());
        assert!(gate.authorize("click", true, false, now).is_err());
        assert!(gate.authorize("click", true, true, now + Duration::from_secs(10)).is_err());
        assert!(gate.authorize("click", true, false, now).is_err());
        gate.authorize("click", true, true, now).unwrap();
        assert!(gate.authorize("click", true, true, now).is_err());
        gate.authorize("scroll", false, false, now).unwrap();
    }

    #[test]
    fn typing_cannot_submit_or_embed_controls() {
        for bad in ["", "send\r", "ok\n", "one\ttwo", "\u{1b}", "\u{2028}", "\u{2029}", "\u{202e}"] {
            assert!(!single_line(bad));
        }
        assert!(single_line("Hello 世界"));
    }

    #[test]
    fn approval_exemption_ends_at_boundary() {
        let rect = Some((-40., 10., 100., 40.));
        assert!(approval_input(true, rect, true, false, -39., 20.));
        assert!(approval_input(true, rect, false, true, 300., 200.));
        assert!(!approval_input(false, rect, true, false, 10., 12.));
        assert!(!approval_input(true, rect, true, false, 60., 20.));
        assert!(!approval_input(true, rect, false, false, 0., 20.));
        assert!(!approval_input(true, None, true, false, 0., 20.));
    }
}
use std::time::{Duration, Instant};

pub(crate) type Rect = (f64, f64, f64, f64);

pub(crate) fn approval_input(pending: bool, rect: Option<Rect>, left: bool, motion: bool, x: f64, y: f64) -> bool {
    pending && rect.is_some_and(|(l,t,w,h)| motion || (left && x >= l && x < l+w && y >= t && y < t+h))
}

pub(crate) fn single_line(text: &str) -> bool {
    !text.is_empty() && text.len() <= 4096 && !text.chars().any(|c| c.is_control()
        || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

pub(crate) struct Gate<T>(pub(crate) Option<(T, Instant)>);

impl<T> Default for Gate<T> {
    fn default() -> Self { Self(None) }
}

impl<T: PartialEq> Gate<T> {
    pub(crate) fn authorize(&mut self, proposal:T, sensitive:bool, confirmed:bool, now:Instant) -> Result<(),String> {
        match (self.0.take(), confirmed) {
            (Some((saved, at)), true) if saved == proposal && now.duration_since(at) < Duration::from_secs(10) => Ok(()),
            (None, false) if sensitive => {
                self.0 = Some((proposal, now));
                Err("confirmation_required".into())
            }
            (None, false) => Ok(()),
            _ => Err("Approval expired or the control changed. Start again.".into()),
        }
    }
}
#[cfg(test)]
#[test]
fn observation_cannot_redirect_type_or_use_ambiguous_labels() {
    assert!(same_focus(&(1, 2, 3), &(1, 2, 3)));
    assert!(!same_focus(&(1, 2, 3), &(1, 2, 4)));
    assert!(!same_focus(&(1, 2, 3), &(4, 2, 3)));
    assert!(unique_label("AXButton Save", ["AXButton Save","AXButton Cancel"]));
    assert!(!unique_label("AXButton Save", ["AXButton Save","AXButton Save"]));
    assert!(!unique_label("", [""]));
    assert!(!unique_label("AXButton Save", ["AXButton Cancel"]));
}
pub(crate) fn same_focus<T: PartialEq>(expected:&T, current:&T) -> bool {
    expected == current
}

pub(crate) fn unique_label<'a>(wanted:&str, labels:impl IntoIterator<Item=&'a str>) -> bool {
    !wanted.is_empty() && labels.into_iter().filter(|&label| label == wanted).take(2).count() == 1
}

#[cfg(test)]
#[test]
fn diagnostics_distinguish_revocation_identity_and_accessibility_without_values() {
    let mut codes = std::collections::HashSet::new();
    for error in [
        monitor_active(false, "before").unwrap_err(),
        target_matches(false, true).unwrap_err(),
        target_matches(true, false).unwrap_err(),
        monitor_active(false, "after").unwrap_err(),
        window_number(-25204, 0).unwrap_err(),
        window_number(0, 0).unwrap_err(),
        focused_window(1234567,7654321).unwrap_err(),
    ] {
        assert!(codes.insert(error.clone()));
        assert!(!error.contains("1234567") && !error.contains("7654321"));
    }
    assert!(target_matches(true,true).is_ok());
    assert_eq!(window_number(0,1234567).unwrap(),1234567);
    assert!(focused_window(1234567,1234567).is_ok());
}
pub(crate) fn monitor_active(active:bool, stage:&'static str) -> Result<(),String> {
    if active { Ok(()) } else { Err(format!("Control stopped [monitor-{stage}].")) }
}

pub(crate) fn target_matches(display:bool, bundle:bool) -> Result<(),String> {
    if !display { return Err("Selected display changed [display].".into()); }
    if !bundle { return Err("Selected application changed [bundle].".into()); }
    Ok(())
}

pub(crate) fn window_number(status:i32, number:u32) -> Result<u32,String> {
    if status != 0 { return Err(format!("Cannot identify window [window-bridge, {status}].")); }
    if number == 0 { return Err("No window number [window-zero].".into()); }
    Ok(number)
}

pub(crate) fn focused_window(current:u32, selected:u32) -> Result<(),String> {
    if current != selected { return Err("Focus moved to a different window [window-focus].".into()); }
    Ok(())
}
