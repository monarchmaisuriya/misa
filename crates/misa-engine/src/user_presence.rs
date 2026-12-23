//! Asks the Mac's owner to confirm with Touch ID or the login password before
//! a command shows the data key or takes encryption off Misa's data.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};

/// How long the owner has to answer the system prompt.
const ANSWER_TIME: Duration = Duration::from_secs(300);

/// Shows the system prompt with `reason` and returns only after the owner
/// confirmed. Any other answer, or no way to ask, refuses.
pub fn confirm_owner(reason: &str) -> anyhow::Result<()> {
    let context = unsafe { LAContext::new() };
    let policy = LAPolicy::DeviceOwnerAuthentication;
    if let Err(e) = unsafe { context.canEvaluatePolicy_error(policy) } {
        anyhow::bail!(
            "this Mac cannot confirm its owner right now ({}), so the command was not run",
            e.localizedDescription()
        );
    }
    let (tx, rx) = mpsc::channel::<Result<(), String>>();
    let reply = RcBlock::new(move |ok: Bool, error: *mut NSError| {
        let answer = if ok.as_bool() {
            Ok(())
        } else if let Some(error) = unsafe { error.as_ref() } {
            Err(error.localizedDescription().to_string())
        } else {
            Err("not confirmed".to_string())
        };
        let _ = tx.send(answer);
    });
    unsafe { context.evaluatePolicy_localizedReason_reply(policy, &NSString::from_str(reason), &reply) };
    match rx.recv_timeout(ANSWER_TIME) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(why)) => anyhow::bail!("the owner was not confirmed ({why}), so the command was not run"),
        Err(_) => anyhow::bail!("no answer to the confirmation prompt, so the command was not run"),
    }
}
