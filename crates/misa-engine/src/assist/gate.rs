#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delayed_launch_cannot_cross_stop_or_restart() {
        let mut gate = Gate::default();
        let before = gate.nonce.clone();
        gate.revoke();
        assert!(gate.start(&before).is_err());
        let start = gate.nonce.clone();
        let generation = gate.start(&start).unwrap();
        assert!(gate.start(&start).is_err());
        assert!(gate.start(&gate.nonce.clone()).is_err());
        gate.revoke();
        assert!(!gate.current(generation));
        assert!(gate.start(&start).is_err());
        assert!(Gate::default().start(&gate.nonce).is_err());
    }

    #[test]
    fn only_the_latest_observation_can_act_once() {
        let mut gate = Gate::default();
        let generation = gate.start(&gate.nonce.clone()).unwrap();
        let a = gate.observe(generation).unwrap();
        let b = gate.observe(generation).unwrap();
        assert!(gate.claim(generation, a).is_err());
        assert!(gate.claim(generation, 0).is_err());
        gate.claim(generation, b).unwrap();
        assert!(gate.claim(generation, b).is_err());
        gate.revoke();
        assert!(gate.observe(generation).is_err());
    }
}

use uuid::Uuid;
use std::time::{Duration, Instant};

pub(super) struct Gate {
    pub nonce: String,
    pub generation: u64,
    pub active: bool,
    observation: u64,
    captured: Option<Instant>,
}

impl Default for Gate {
    fn default() -> Self {
        Self { nonce: Uuid::new_v4().to_string(), generation: 0, active: false, observation: 0, captured: None }
    }
}

impl Gate {
    pub fn revoke(&mut self) {
        self.generation += 1;
        self.nonce = Uuid::new_v4().to_string();
        self.active = false;
        self.captured = None;
    }

    pub fn start(&mut self, nonce: &str) -> Result<u64, String> {
        if self.active || nonce != self.nonce {
            return Err("Session changed. Review the current settings and start again.".into());
        }
        self.revoke();
        self.active = true;
        Ok(self.generation)
    }

    pub fn current(&self, generation: u64) -> bool {
        self.active && self.generation == generation
    }

    pub fn observe(&mut self, generation: u64) -> Result<u64, String> {
        if !self.current(generation) {
            return Err("Session ended.".into());
        }
        self.observation += 1;
        self.captured = Some(Instant::now());
        Ok(self.observation)
    }

    pub fn claim(&mut self, generation: u64, id: u64) -> Result<(), String> {
        if !self.current(generation) || id == 0 || id != self.observation ||
            !self.captured.is_some_and(|at| at.elapsed() < Duration::from_secs(30)) {
            return Err("This observation is stale. Ask again.".into());
        }
        self.captured = None;
        Ok(())
    }
}
