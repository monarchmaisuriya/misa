use std::time::Duration;

#[cfg(test)]
mod tests {
    use super::*;

    fn no_pages(_:bool) -> Result<Vec<Page<()>>,String> {
        Err("No pages".into())
    }

    fn sample() -> Bar {
        Bar { bounds:Some((0.,1.)), value:0.5, writable:true, increment:true, decrement:true }
    }

    #[test]
    fn select_once_for_direction_and_clamp() {
        assert_eq!(sample().plan(100,no_pages).unwrap().operation,Operation::Set(0.55));
        assert_eq!(sample().plan(-2000,no_pages).unwrap().operation,Operation::Set(0.));
        assert_eq!(sample().plan(2000,no_pages).unwrap().operation,Operation::Set(1.));
        let buttons = Bar {writable:false,..sample()};
        assert_eq!(buttons.plan(100,no_pages).unwrap().operation,Operation::Increment);
        assert_eq!(buttons.plan(-100,no_pages).unwrap().operation,Operation::Decrement);
        assert!(Bar {increment:false,..buttons}.plan(100,no_pages).is_err());
        assert!(Bar {decrement:false,..buttons}.plan(-100,no_pages).is_err());
    }

    #[test]
    fn range_boundary_or_changed_state_cannot_authorize_original_step() {
        for bar in [Bar{bounds:Some((f64::NAN,1.)),..sample()},Bar{bounds:Some((0.,f64::INFINITY)),..sample()},
            Bar{value:f64::NAN,..sample()},Bar{value:-1.,..sample()},Bar{bounds:Some((1.,1.)),..sample()},
            Bar{bounds:Some((0.,-1.)),..sample()}, Bar{value:1.,..sample()}] {
            assert!(bar.plan(100,no_pages).is_err());
        }
        assert!(Bar{value:0.,..sample()}.plan(-1,no_pages).is_err());
        for dy in [0,i32::MIN,2001] { assert!(sample().plan(dy,no_pages).is_err()); }
        let first = sample().plan(100,no_pages).unwrap();
        assert_ne!(first,Bar{value:0.51,..sample()}.plan(100,no_pages).unwrap());
        assert_ne!(first,Bar{writable:false,..sample()}.plan(100,no_pages).unwrap());
    }

    #[test]
    fn failed_request_never_repeats_and_readback_is_independent() {
        let plan = sample().plan(100,no_pages).unwrap();
        for (status,after,expected) in [
            (-25204,Some(0.55),"moved"),(-25204,None,"unknown"),
            (-25206,Some(0.5),"unchanged"),(0,None,"unknown"),
            (0,Some(0.5),"unchanged"),(0,Some(0.3),"opposite"),
            (0,Some(f64::NAN),"unknown"),(0,Some(1.5),"unknown")] {
            let mut calls = 0;
            let error = plan.constant(|_| { calls += 1; (status,after) }).unwrap_err();
            assert_eq!(calls,1);
            assert!(error.contains(expected) && error.contains(&status.to_string()));
        }
        assert!(plan.constant(|_| (0,Some(0.55))).is_ok());
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bar {
    pub bounds: Option<(f64,f64)>,
    pub value: f64,
    pub writable: bool,
    pub increment: bool,
    pub decrement: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Operation<T> {
    Page(T),
    Set(f64),
    Increment,
    Decrement,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Plan<T> {
    bar: Bar,
    down: bool,
    operation: Operation<T>,
}

pub(crate) fn bounds(min:Result<Option<f64>,String>,max:Result<Option<f64>,String>) -> Result<Option<(f64,f64)>,String> {
    match (min?,max?) {
        (None,None) => Ok(None),
        (Some(lo),Some(hi)) if (hi-lo).is_finite() && hi > lo => Ok(Some((lo,hi))),
        _ => Err("Invalid or incomplete scroll bounds.".into()),
    }
}

pub(crate) struct Page<T> {
    pub id:T,
    pub down:bool,
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) enum PageEvidence { Explicit, BarAction }

pub(crate) fn page_evidence(listed:bool, read:Result<Option<bool>,String>) -> Result<PageEvidence,String> {
    match (listed,read?) {
        (true,Some(true)) => Ok(PageEvidence::Explicit),
        // The verified enabled bar exposes this action without a separate state.
        (false,None) => Ok(PageEvidence::BarAction),
        _ => Err("Page disabled or inconsistent enabled attribute.".into()),
    }
}

pub(crate) fn requested_page(role:&str, subrole:&str, down:bool) -> bool {
    role == "AXButton" && subrole == if down { "AXIncrementPage" } else { "AXDecrementPage" }
}

impl Bar {
    pub fn plan<T>(self, dy:i32, pages:impl FnOnce(bool)->Result<Vec<Page<T>>,String>) -> Result<Plan<T>,String> {
        if !(1..=2000).contains(&dy.unsigned_abs()) || !self.value.is_finite() {
            return Err("Invalid scroll position or distance.".into());
        }
        let down = dy > 0;
        if let Some((min,max)) = self.bounds {
            let range = max - min;
            if !range.is_finite() || range <= 0. || !(min..=max).contains(&self.value) {
                return Err("Invalid scroll range.".into());
            }
            if (down && self.value == max) || (!down && self.value == min) {
                return Err("Already at the scroll boundary.".into());
            }
            if self.writable {
                let next = (self.value + range * (dy as f64 / 2000.)).clamp(min,max);
                if next == self.value { return Err("Scroll step is too small.".into()); }
                return Ok(Plan {bar:self,down,operation:Operation::Set(next)});
            }
            if (down && self.increment) || (!down && self.decrement) {
                let operation = if down { Operation::Increment } else { Operation::Decrement };
                return Ok(Plan {bar:self,down,operation});
            }
        }
        let mut matches = pages(down)?.into_iter().filter(|page| page.down == down);
        let page = matches.next().ok_or("No accessible page button for this direction.")?;
        if matches.next().is_some() { return Err("Ambiguous page button.".into()); }
        Ok(Plan {bar:self,down,operation:Operation::Page(page.id)})
    }
}

// A page press can return before the first animation frame. Never repeat the
// operation. Only a stable, directional position inside this window confirms it.
pub(super) const LIMIT:Duration = Duration::from_millis(750);
const STABLE:Duration = Duration::from_millis(50);
const SAMPLE:Duration = Duration::from_millis(16);

impl<T> Plan<T> {
    pub fn bounds(&self) -> Option<(f64,f64)> { self.bar.bounds }

    pub fn apply(self, dispatch:impl FnOnce(Operation<T>)->i32,
        mut read:impl FnMut()->Option<f64>, active:impl Fn()->bool,
        verify:impl Fn()->Result<(),String>, elapsed:impl Fn()->Duration,
        wait:impl Fn(Duration)) -> Result<(),String> {
        let live = || active() && elapsed() < LIMIT;
        if !live() { return Err("Scroll cancelled before dispatch.".into()); }
        let status = dispatch(self.operation);
        let mut previous = self.bar.value;
        let mut changed = None;
        let mut first = true;
        let movement = loop {
            if !live() { break "cancelled or timed out"; }
            if !first {
                verify()?;
                if !live() { break "cancelled or timed out"; }
            }
            first = false;
            let sample_started = elapsed();
            let sample = read();
            if !live() { break "cancelled or timed out"; }
            let Some(value) = sample.filter(|v| v.is_finite()
                && self.bar.bounds.is_none_or(|(lo,hi)| (lo..=hi).contains(v))) else { break "unknown"; };
            verify()?;
            if !live() { break "cancelled or timed out"; }
            if value != previous && (value > previous) != self.down { break "opposite or reversed"; }
            if status != 0 { break if value == previous { "unchanged" } else { "moved" }; }
            if value != previous {
                previous = value;
                changed = Some(elapsed());
            } else if changed.is_some_and(|at| sample_started.saturating_sub(at) >= STABLE) {
                if live() { return Ok(()); }
                break "cancelled or timed out";
            }
            let remaining = LIMIT.saturating_sub(elapsed());
            wait(SAMPLE.min(remaining));
            if elapsed() >= LIMIT {
                break if changed.is_some() { "not settled before timeout" } else { "unchanged at timeout" };
            }
        };
        Err(format!("Scroll stopped [AX {status}, observed position {movement}]. Check the window before continuing."))
    }

    #[cfg(test)]
    fn constant(self, dispatch:impl FnOnce(Operation<T>)->(i32,Option<f64>)) -> Result<(),String> {
        let time = std::cell::Cell::new(Duration::ZERO);
        let value = std::cell::Cell::new(None);
        self.apply(|op| {
            let (status,sample) = dispatch(op);
            value.set(sample);
            status
        },|| value.get(),|| true,|| Ok(()),|| time.get(),|step| time.set(time.get()+step))
    }
}

#[cfg(test)]
mod pages {
    use super::*;

    #[test]
    fn direct_operation_never_queries_unrelated_children() {
        for writable in [true,false] {
            let bar = Bar {bounds:Some((0.,10.)),value:3.,writable,increment:true,decrement:true};
            assert!(bar.plan::<()>(1, |_| panic!("unexpected child access")).is_ok());
        }
        assert!(!requested_page("AXButton","AXIncrementArrow",true));
        assert!(!requested_page("AXButton","AXDecrementPage",true));
        assert!(!requested_page("AXGroup","AXIncrementPage",true));
        assert!(requested_page("AXButton","AXIncrementPage",true));
        assert!(requested_page("AXButton","AXDecrementPage",false));
    }

    #[test]
    fn page_attribute_evidence_must_agree_and_remain_identical() {
        let bar = Bar {bounds:None,value:0.,writable:true,increment:false,decrement:false};
        let plan = |listed,read| bar.plan(100, |down| {
            Ok(vec![Page {id:(7,page_evidence(listed,read)?),down}])
        });
        let action = plan(false,Ok(None)).unwrap();
        let explicit = plan(true,Ok(Some(true))).unwrap();
        assert_ne!(action,explicit);
        assert!(action.constant(|op| {
            assert_eq!(op,Operation::Page((7,PageEvidence::BarAction)));
            (0,Some(0.1))
        }).is_ok());
        assert!(plan(true,Ok(None)).is_err());
        assert!(plan(false,Ok(Some(true))).is_err());
        for listed in [true,false] {
            assert!(plan(listed,Ok(Some(false))).is_err());
            for error in ["no value","timeout","malformed"] {
                assert!(plan(listed,Err(error.into())).is_err());
            }
        }
    }

    #[test]
    fn only_two_explicitly_unsupported_bounds_allow_unbounded_page() {
        assert_eq!(bounds(Ok(None),Ok(None)).unwrap(),None);
        assert_eq!(bounds(Ok(Some(2.)),Ok(Some(9.))).unwrap(),Some((2.,9.)));
        for bad in [Ok(Some(1.)),Err("timeout".into()),Err("malformed".into())] {
            assert!(bounds(bad.clone(),Ok(None)).is_err());
            assert!(bounds(Ok(None),bad).is_err());
        }
    }

    #[test]
    fn one_matching_page_binds_exact_child_and_measures_direction() {
        let bar = Bar{bounds:None,value:42.,writable:true,increment:false,decrement:false};
        let page = |id| Page {id,down:true};
        let first = bar.plan(100,|_| Ok(vec![page(1)])).unwrap();
        assert_ne!(first,bar.plan(100,|_| Ok(vec![page(2)])).unwrap());
        assert!(bar.plan(100,|_| Ok(vec![page(1),page(2)])).is_err());
        assert!(bar.plan(100,|_| Ok(Vec::<Page<u8>>::new())).is_err());
        assert!(bar.plan(-100,|_| Ok(vec![page(1)])).is_err());
        assert!(Bar{value:f64::NAN,..bar}.plan(100,|_| Ok(vec![page(1)])).is_err());
        assert!(first.constant(|op| {assert_eq!(op,Operation::Page(1)); (0,Some(44.))}).is_ok());
        let up = bar.plan(-1,|_| Ok(vec![Page{id:3,down:false},page(1)])).unwrap();
        assert!(up.constant(|op| {assert_eq!(op,Operation::Page(3)); (-25204,Some(40.))}).unwrap_err().contains("moved"));
    }
}

#[cfg(test)]
mod outcomes {
    use super::*;

    #[test]
    fn delayed_page_movement_after_zero_is_confirmed_without_a_second_send() {
        let bar = Bar{bounds:None,value:0.,writable:true,increment:false,decrement:false};
        let plan = bar.plan(100,|down| Ok(vec![Page{id:7,down}])).unwrap();
        let mut sends = 0;
        let mut samples = [0.,0.11087645195353749,0.11087645195353749].into_iter();
        let time = std::cell::Cell::new(Duration::ZERO);
        let result = plan.apply(|_| { sends += 1; 0 },|| samples.next(),|| true,
            || Ok(()),|| time.get(),|_| time.set(time.get()+Duration::from_millis(60)));
        assert_eq!(sends,1);
        assert_eq!(result,Ok(()),"delayed movement on the same bar");
    }

    #[test]
    fn reversal_transient_and_invalid_reads_stop_without_replay() {
        let bar = Bar{bounds:Some((0.,1.)),value:0.5,writable:true,increment:false,decrement:false};
        let plan = bar.plan::<()>(100,|_| unreachable!()).unwrap();
        for second in [Some(0.5),Some(0.54),Some(1.1),None,Some(f64::NAN)] {
            let mut samples = [Some(0.55),second].into_iter();
            let mut sends = 0;
            let time = std::cell::Cell::new(Duration::ZERO);
            let result = plan.apply(|_| {sends+=1; 0},|| samples.next().unwrap(),|| true,
                || Ok(()),|| time.get(),|step| time.set(time.get()+step));
            assert!(result.is_err(),"accepted {second:?}");
            assert_eq!(sends,1);
        }
    }

    #[test]
    fn late_or_changed_recipient_cannot_confirm_movement() {
        let bar = Bar{bounds:Some((0.,1.)),value:0.5,writable:true,increment:false,decrement:false};
        let plan = bar.plan::<()>(-100,|_| unreachable!()).unwrap();
        for reason in ["late","focus","recipient","authority"] {
            let time = std::cell::Cell::new(Duration::ZERO);
            let reads = std::cell::Cell::new(0);
            let mut sends = 0;
            let result = plan.apply(|_| { sends+=1; 0 },|| {
                reads.set(reads.get()+1);
                if reads.get()==2 && reason=="late" { time.set(LIMIT); }
                Some(0.4)
            },|| reason!="authority" || reads.get()<2,|| {
                if reads.get()==2 && matches!(reason,"focus"|"recipient") { return Err(reason.into()); }
                Ok(())
            },|| time.get(),|_| time.set(time.get()+STABLE));
            assert!(result.is_err(),"accepted {reason}");
            assert_eq!((reads.get(),sends),(2,1));
        }
    }

    #[test]
    fn stop_during_blocked_read_rejects_result_and_ends_observation() {
        use std::sync::{Barrier,atomic::{AtomicBool,Ordering}};
        let bar = Bar{bounds:Some((0.,1.)),value:0.5,writable:true,increment:false,decrement:false};
        let plan = bar.plan::<()>(100,|_| unreachable!()).unwrap();
        let active = AtomicBool::new(true);
        let blocked = Barrier::new(2);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let mut reads = 0;
                let mut sends = 0;
                let result = plan.apply(|_| { sends+=1; 0 },|| {
                    reads+=1;
                    assert_eq!(reads,1);
                    blocked.wait();
                    blocked.wait();
                    Some(0.55)
                },|| active.load(Ordering::Acquire),|| Ok(()),|| Duration::ZERO,|_| panic!("polled after Stop"));
                assert_eq!(sends,1);
                assert!(result.is_err());
            });
            blocked.wait();
            active.store(false,Ordering::Release);
            blocked.wait();
            worker.join().unwrap();
        });
    }

    #[test]
    fn slow_identity_check_cannot_make_a_short_pulse_look_stable() {
        let bar = Bar{bounds:None,value:0.,writable:false,increment:false,decrement:false};
        let plan = bar.plan(1,|down| Ok(vec![Page{id:7,down}])).unwrap();
        let reads = std::cell::Cell::new(0);
        let clock = std::cell::Cell::new(Duration::ZERO);
        let result = plan.apply(|_| 0,|| {
            reads.set(reads.get()+1);
            Some(if reads.get()<=2 {0.5} else {0.})
        },|| true,|| {
            if reads.get()==2 { clock.set(STABLE); }
            Ok(())
        },|| clock.get(),|step| clock.set(clock.get()+step));
        assert!(result.is_err(),"accepted two samples only 16ms apart");
    }
}
