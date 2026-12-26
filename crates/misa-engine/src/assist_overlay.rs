//! Main-thread panels. Only the controls accept pointer input.
mod geometry;
mod ink;

use crate::{assist::{self, State}, assist_control};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::*;
use objc2_foundation::{MainThreadMarker, NSObject, NSPoint, NSRect, NSSize, NSString};
use serde_json::json;
use std::{cell::RefCell, time::{Duration, Instant}};

fn frame(x:f64,y:f64,w:f64,h:f64) -> NSRect {
    NSRect::new(NSPoint::new(x,y),NSSize::new(w,h))
}

fn panel(mtm:MainThreadMarker, rect:NSRect, passive:bool) -> Retained<NSPanel> {
    let style=NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let p=NSPanel::initWithContentRect_styleMask_backing_defer(NSPanel::alloc(mtm),rect,style,NSBackingStoreType::Buffered,false);
    p.setFloatingPanel(true);
    p.setHidesOnDeactivate(false);
    p.setBecomesKeyOnlyIfNeeded(true);
    p.setIgnoresMouseEvents(passive);
    p.setLevel(NSPopUpMenuWindowLevel - isize::from(passive));
    p.setHasShadow(!passive);
    p.setOpaque(false);
    p.setBackgroundColor(Some(&NSColor::clearColor()));
    p.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
    // SAFETY: only the owning Rust value releases this window.
    unsafe { p.setReleasedWhenClosed(false) };
    p
}

fn backdrop(view:&NSView, rect:NSRect, radius:f64, mtm:MainThreadMarker) {
    let shape=NSBox::new(mtm);
    shape.setBoxType(NSBoxType::Custom);
    shape.setTitlePosition(NSTitlePosition::NoTitle);
    shape.setCornerRadius(radius);
    shape.setBorderWidth(1.);
    shape.setBorderColor(&NSColor::separatorColor());
    shape.setFillColor(&NSColor::windowBackgroundColor());
    shape.setFrame(rect);
    view.addSubview(&shape);
}

fn label(view:&NSView, rect:NSRect, size:f64, mtm:MainThreadMarker) -> Retained<NSTextField> {
    let text=NSTextField::labelWithString(&NSString::from_str(""),mtm);
    text.setTextColor(Some(&NSColor::labelColor()));
    text.setFont(Some(&NSFont::systemFontOfSize(size)));
    text.setFrame(rect);
    view.addSubview(&text);
    text
}

#[link(name="CoreGraphics",kind="framework")]
unsafe extern "C" {
    fn CGEventGetIntegerValueField(event:*const std::ffi::c_void,field:u32)->i64;
}

fn user_release(button:&NSButton) -> bool {
    let Some(window)=button.window() else { return false };
    let Some(event)=window.currentEvent() else { return false };
    if event.r#type()!=NSEventType::LeftMouseUp || event.windowNumber()!=window.windowNumber() { return false; }
    // SAFETY: NSEvent retains the borrowed CGEvent through the field lookup.
    // kCGEventSourceUnixProcessID identifies input posted by a process.
    unsafe {
        let raw:*const std::ffi::c_void=msg_send![&*event, CGEvent];
        !raw.is_null() && CGEventGetIntegerValueField(raw,41)==0
    }
}

#[derive(Default)]
struct Actions {
    pending: RefCell<Option<(String,Instant)>>,
    details: RefCell<bool>,
}

define_class!(
    // SAFETY: actions target this main-thread object for the lifetime of its buttons.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Actions]
    struct AssistButtons;

    impl AssistButtons {
        #[unsafe(method(pressed:))]
        fn pressed(&self, button:&NSButton) {
            let actions=self.ivars();
            match button.tag() {
                0=>assist::dispatch(json!({"op":"stop"})),
                1=>{ let mut show=actions.details.borrow_mut(); *show=!*show; }
                2|3=>{
                    let pending=actions.pending.borrow();
                    let Some((id,shown))=pending.as_ref() else {return};
                    if button.tag()==2 { assist::dispatch(json!({"op":"deny","id":id})); }
                    else if shown.elapsed()>=Duration::from_millis(500) && user_release(button) {
                        assist::dispatch(json!({"op":"approve","id":id}));
                    }
                }
                4=>assist::dispatch(json!({"op":"clear"})),
                _=>{}
            }
        }
    }
);

fn button(view:&NSView, actions:&AssistButtons, tag:isize, text:&str, rect:NSRect, mtm:MainThreadMarker) -> Retained<NSButton> {
    // SAFETY: pressed: is the selector above, and the panel keeps actions alive.
    let b=unsafe {NSButton::buttonWithTitle_target_action(&NSString::from_str(text),Some(actions),Some(sel!(pressed:)),mtm)};
    b.setTag(tag);
    b.setFrame(rect);
    view.addSubview(&b);
    b
}

struct Overlay {
    session:String,
    bar:Retained<NSPanel>,
    stop:Retained<NSButton>,
    opened:Instant,
    wave:[Retained<NSBox>;6],
    status:Retained<NSTextField>,
    indicators:Retained<NSTextField>,
    detail:Retained<NSPanel>,
    summary:Retained<NSTextField>,
    consent:Retained<NSPanel>,
    question:Retained<NSTextField>,
    approve:Retained<NSButton>,
    readable:bool,
    actions:Retained<AssistButtons>,
    ink:Option<ink::Canvas>,
}

impl Overlay {
    fn new(mtm:MainThreadMarker, visible:NSRect, session:&str)->Self {
        let object=AssistButtons::alloc(mtm).set_ivars(Actions::default());
        // SAFETY: NSObject init returns the owned target.
        let actions:Retained<AssistButtons>=unsafe {msg_send![super(object), init]};
        let bar=panel(mtm,frame((visible.mid().x-164.5).round(),(visible.max().y-82.).round(),329.,55.),false);
        bar.setMovableByWindowBackground(true);
        let content=bar.contentView().expect("NSPanel content view");
        backdrop(&content,frame(0.,0.,329.,55.),27.5,mtm);
        let wave=std::array::from_fn(|i| {
            let bar=NSBox::new(mtm);
            bar.setBoxType(NSBoxType::Custom);
            bar.setTitlePosition(NSTitlePosition::NoTitle);
            bar.setBorderWidth(0.);
            bar.setCornerRadius(1.);
            let h=geometry::wave(i,false,0.);
            bar.setFrame(frame(43.+4.*i as f64,(55.-h)/2.,2.,h));
            content.addSubview(&bar);
            bar
        });
        let status=label(&content,frame(73.,26.,138.,18.),13.,mtm);
        status.setFont(Some(&NSFont::boldSystemFontOfSize(13.)));
        let indicators=label(&content,frame(73.,10.,138.,16.),11.,mtm);
        button(&content,&actions,1,"…",frame(219.,11.5,32.,32.),mtm).setToolTip(Some(&NSString::from_str("Session details")));
        let stop=button(&content,&actions,0,"Stop",frame(255.,11.5,58.,32.),mtm);
        let detail=panel(mtm,frame(0.,0.,460.,400.),false);
        let content=detail.contentView().expect("NSPanel content view");
        backdrop(&content,frame(0.,0.,460.,400.),14.,mtm);
        let summary=NSTextField::wrappingLabelWithString(&NSString::from_str(""),mtm);
        summary.setFrame(frame(16.,58.,428.,326.));
        content.addSubview(&summary);
        button(&content,&actions,4,"Clear drawings",frame(14.,13.,140.,32.),mtm);
        button(&content,&actions,1,"Close",frame(358.,13.,88.,32.),mtm);
        let consent=panel(mtm,frame(0.,0.,460.,148.),false);
        let content=consent.contentView().expect("NSPanel content view");
        backdrop(&content,frame(0.,0.,460.,148.),14.,mtm);
        let question=NSTextField::wrappingLabelWithString(&NSString::from_str(""),mtm);
        question.setPreferredMaxLayoutWidth(428.);
        question.setFrame(frame(16.,54.,428.,80.));
        content.addSubview(&question);
        button(&content,&actions,2,"Cancel",frame(220.,12.,100.,32.),mtm);
        let approve=button(&content,&actions,3,"Allow once",frame(322.,12.,124.,32.),mtm);
        Self {session:session.into(),bar,stop,opened:Instant::now(),wave,status,indicators,detail,summary,consent,question,approve,readable:false,actions,ink:None}
    }

    fn stop_visible(&self) -> bool {
        self.bar.isVisible() && self.bar.isOnActiveSpace() && self.stop.isEnabled()
            && self.stop.window().is_some_and(|w|w.windowNumber()==self.bar.windowNumber())
            && !self.stop.isHiddenOrHasHiddenAncestor() && self.stop.title().to_string()=="Stop"
            && self.stop.frame().size.width>0. && self.stop.frame().size.height>0.
            // A panel can still report visible while another window covers Stop.
            && NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
                self.bar.convertRectToScreen(self.stop.frame()).mid(),0,self.bar.mtm()) == self.bar.windowNumber()
    }

    fn update(&mut self, state:&State, height:f64, visible:NSRect, mtm:MainThreadMarker) {
        let bounds=self.bar.screen().map_or(visible,|s|s.visibleFrame());
        let rect=self.bar.frame();
        let x=rect.min().x.max(bounds.min().x).min(bounds.max().x-329.);
        let y=rect.min().y.max(bounds.min().y).min(bounds.max().y-55.);
        if x!=rect.min().x || y!=rect.min().y { self.bar.setFrameOrigin(NSPoint::new(x,y)); }
        let color=if state.mic {NSColor::systemOrangeColor()} else {NSColor::labelColor()};
        let reduced=NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        // This reflects provider speech events or local listening, never audio levels.
        let pulse=state.mic && !reduced && (state.phase=="listening" || state.status=="Hearing speech");
        let seconds=self.opened.elapsed().as_secs_f64();
        for (i,bar) in self.wave.iter().enumerate() {
            let h=geometry::wave(i,pulse,seconds);
            bar.setFrame(frame(43.+4.*i as f64,(55.-h)/2.,2.,h));
            bar.setFillColor(&color);
        }
        let status=headline(&state.status,&state.transcript);
        self.status.setStringValue(&NSString::from_str(status));
        let info=indicators(state);
        self.indicators.setStringValue(&NSString::from_str(&info));
        let detail=if state.provider.is_empty() || info==state.provider {
            info
        } else {
            format!("{info} · {}",state.provider)
        };
        self.indicators.setToolTip(Some(&NSString::from_str(&detail)));
        if !self.bar.isVisible() { self.bar.orderFrontRegardless(); }
        if self.stop_visible() { assist::visible(&state.session_id); }
        let left=(x+164.5-230.).max(bounds.min().x).min(bounds.max().x-460.);
        let place=|h:f64| {
            let below=y-8.-h;
            let bottom=if below<bounds.min().y { (y+63.).min(bounds.max().y-h) } else { below };
            NSPoint::new(left,bottom)
        };
        let actions=self.actions.ivars();
        if let Some(p)=&state.pending {
            self.detail.orderOut(None);
            let mut pending=actions.pending.borrow_mut();
            if pending.as_ref().is_none_or(|(id,_)|id!=&p.id) {
                *pending=Some((p.id.clone(),Instant::now()));
                self.approve.setEnabled(false);
                let mut summary=format!("Allow this action once?\n{}",p.label);
                if let Some(text)=&p.preview {
                    summary.push_str(&format!("\n{text:?}"));
                }
                self.question.setStringValue(&NSString::from_str(&summary));
                let needed=self.question.sizeThatFits(NSSize::new(428.,10000.));
                self.readable=needed.width<=428. && needed.height<=80. && needed.height>0.;
                if !self.readable {
                    self.question.setStringValue(&NSString::from_str("Action too long to review safely. Cancel and try a shorter action."));
                }
            }
            let origin=place(148.);
            self.consent.setFrameOrigin(origin);
            assist_control::approval_rect(Some((left+220.,height-origin.y-44.,226.,32.)));
            if !self.consent.isVisible() { self.consent.orderFrontRegardless(); }
            let settled=pending.as_ref().is_some_and(|(_,shown)|shown.elapsed()>=Duration::from_millis(500));
            self.approve.setEnabled(settled && self.readable);
        } else {
            if actions.pending.borrow_mut().take().is_some() { self.question.setStringValue(&NSString::from_str("")); }
            assist_control::approval_rect(None);
            self.consent.orderOut(None);
            if *actions.details.borrow() {
                self.detail.setFrameOrigin(place(400.));
                self.summary.setStringValue(&NSString::from_str(&format!("{}\n{}\n\n{}\n\n{}",detail,state.status,state.transcript,state.answer)));
                if !self.detail.isVisible() { self.detail.orderFrontRegardless(); }
            } else { self.detail.orderOut(None); }
        }
        ink::update(&mut self.ink,state,height,visible,reduced,mtm);
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        assist_control::approval_rect(None);
        self.bar.orderOut(None);
        self.consent.orderOut(None);
        self.detail.orderOut(None);
    }
}

thread_local! {static VIEW:RefCell<Option<Overlay>>=const { RefCell::new(None) };}

pub fn render(state:&State) {
    let Some(mtm)=MainThreadMarker::new() else {return};
    VIEW.with(|slot| {
        let mut slot=slot.borrow_mut();
        if !state.active || slot.as_ref().is_some_and(|o|o.session!=state.session_id) { slot.take(); }
        if !state.active { return; }
        let Some(screen)=NSScreen::screens(mtm).firstObject() else {return};
        let visible=screen.visibleFrame();
        let overlay=slot.get_or_insert_with(||Overlay::new(mtm,visible,&state.session_id));
        overlay.update(state,screen.frame().size.height,visible,mtm);
    });
}

#[cfg(all(feature="assist-fixture",debug_assertions))]
pub fn test_bar() -> Option<(Retained<NSPanel>,bool)> {
    VIEW.with(|slot|slot.borrow().as_ref().map(|o|(o.bar.clone(),o.stop_visible())))
}

fn indicators(state:&State)->String {
    let mut flags=Vec::new();
    if state.record { flags.push("REC"); }
    if state.mic { flags.push("Mic"); }
    if state.screen { flags.push("Window"); }
    if state.live { flags.push("Live"); }
    if flags.is_empty() { state.provider.clone() } else { flags.join(" · ") }
}

fn headline<'a>(status:&'a str, transcript:&'a str)->&'a str {
    if transcript.is_empty() || status==crate::assist_provider::NO_REPLY {status} else {transcript}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sharing_flags_fit_on_the_bar_without_a_provider_suffix() {
        let mut state=State { provider:"openai-live".into(), ..Default::default() };
        assert_eq!(indicators(&state),"openai-live");
        state.live=true;
        state.record=true;
        state.mic=true;
        state.screen=true;
        assert_eq!(indicators(&state),"REC · Mic · Window · Live");
        state.mic=false;
        assert_eq!(indicators(&state),"REC · Window · Live");
    }

    #[test]
    fn warning_overrides_old_transcript_until_recovery() {
        assert_eq!(headline("No reply after 15s","Earlier"),"No reply after 15s");
        assert_eq!(headline("Working","Earlier"),"Earlier");
        assert_eq!(headline("Working",""),"Working");
    }

}

#[cfg(all(feature="assist-fixture",debug_assertions))]
pub use ink::test_motion;
