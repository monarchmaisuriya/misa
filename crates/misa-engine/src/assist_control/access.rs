use super::{Action, Mode, Target, gate::{self, single_line}};
use super::scroll::{bounds, page_evidence, requested_page, Bar, Operation, Page, PageEvidence, Plan};
use cidre::{arc, ax, cf, cg};
use ax::UiElement;

unsafe extern "C" {
    // Same window number bridge as misa_a11y::incognito.
    fn _AXUIElementGetWindow(element:&UiElement, id:*mut u32) -> i32;
}

fn id(element:&UiElement) -> Result<u32,String> {
    let mut number = 0;
    // The out parameter lives through this synchronous call.
    let status = unsafe { _AXUIElementGetWindow(element, &mut number) };
    gate::window_number(status, number)
}

fn element(parent:&UiElement, attr:&ax::Attr) -> Option<arc::R<UiElement>> {
    as_element(parent.attr_value(attr).ok()?)
}

fn ax_error(stage:&'static str, error:cidre::os::Error) -> String {
    format!("Accessibility request failed [{stage}, {}].",error.0.get())
}

fn as_element(value:arc::R<cf::Type>) -> Option<arc::R<UiElement>> {
    if value.get_type_id() != UiElement::type_id() { return None; }
    // Checked the concrete CF type before transferring the owned reference.
    Some(unsafe { std::mem::transmute::<arc::R<cf::Type>, arc::R<UiElement>>(value) })
}

fn string(parent:&UiElement, attr:&ax::Attr) -> Option<String> {
    let value = parent.attr_value(attr).ok()?;
    as_string(&value)
}

fn as_string(value:&cf::Type) -> Option<String> {
    if value.get_type_id() != cf::String::type_id() { return None; }
    let s:&cf::String = unsafe { std::mem::transmute::<&cf::Type, &cf::String>(value) };
    Some(s.to_string())
}

fn safe(role:&str, subrole:&str, name:&str) -> bool {
    let config = misa_a11y::UiCaptureConfig::default();
    let lower = format!("{role} {subrole} {name}").to_lowercase();
    !config.is_password_field(Some(subrole), Some(name)) &&
        !["password","passcode","secure","credential","verification code","one-time","api key","private key",
          "secret","terminal","shell","console","command line"].iter().any(|s| lower.contains(s))
}

#[derive(Clone)]
pub(super) struct Element(arc::R<UiElement>);

impl PartialEq for Element {
    fn eq(&self, other:&Self) -> bool { self.0.equal(&other.0) }
}

pub(super) type Focus = (i32,Element,Option<Element>);

pub(super) fn focus(target:&Target, mode:Mode) -> Result<Focus,String> {
    let active_app = UiElement::sys_wide().focused_app().map_err(|e| ax_error("front-app",e))?;
    let front = active_app.pid().map_err(|e| ax_error("front-pid",e))?;
    if mode == Mode::Drive && front != target.pid {
        return Err("Bring the selected window to the front before starting Drive.".into());
    }
    let app = UiElement::with_app_pid(target.pid);
    app.set_messaging_timeout_secs(0.25).map_err(|e| ax_error("focus-timeout",e))?;
    let focused = app.attr_value(ax::attr::focused_window()).map_err(|e| ax_error("window-read",e))?;
    let focused = as_element(focused).ok_or("Accessibility window has an unexpected type [window-type].")?;
    gate::focused_window(id(&focused)?,target.window_id)?;
    let field = match app.focused_ui_element() {
        Ok(field) => {
            check(&field)?;
            Some(field)
        }
        Err(e) if e == ax::err::NO_VALUE => None,
        Err(e) => return Err(ax_error("field-read",e)),
    };
    Ok((front,Element(focused),field.map(Element)))
}

fn check(el:&UiElement) -> Result<(String,String),String> {
    let value = el.attr_value(ax::attr::role()).map_err(|e| ax_error("role-read",e))?;
    let role = as_string(&value).ok_or("Accessibility role has an unexpected type [role-type].")?;
    let subrole = string(el, ax::attr::subrole()).unwrap_or_default();
    let title = string(el, ax::attr::title()).unwrap_or_default();
    let desc = string(el, ax::attr::desc()).unwrap_or_default();
    let identifier = string(el, ax::attr::id()).unwrap_or_default();
    if !safe(&role, &subrole, &format!("{title} {desc} {identifier}")) {
        return Err("Complete sensitive fields manually.".into());
    }
    let label = [title, desc, identifier].into_iter().find(|s| !s.trim().is_empty()).unwrap_or_default();
    Ok((role,label))
}

#[derive(Clone,PartialEq)]
pub(super) struct Identity {
    pub label:String,
    element:Element,
    frame:cg::Rect,
    identifier:String,
    scroll:Option<Plan<(Element,PageEvidence)>>,
}

pub(super) struct Recipient {
    pub identity: Identity,
    el:arc::R<UiElement>,
}

fn point(t:&Target, x:f64, y:f64) -> Result<(f32,f32),String> {
    if !(0.0..=1.).contains(&x) || !(0.0..=1.).contains(&y) { return Err("Point outside window.".into()); }
    Ok((t.x as f32 + (x * t.width.saturating_sub(1) as f64) as f32,
        t.y as f32 + (y * t.height.saturating_sub(1) as f64) as f32))
}

fn number(el:&UiElement, attr:&ax::Attr, stage:&'static str) -> Result<Option<f64>,String> {
    let value = match el.attr_value(attr) {
        Ok(v) => v,
        Err(e) if e == ax::err::ATTR_UNSUPPORTED => return Ok(None),
        Err(e) => return Err(ax_error(stage,e)),
    };
    if value.get_type_id() != cf::Number::type_id() { return Err(format!("Non-numeric scroll property [{stage}].")); }
    // The attribute's dynamic CF type was checked above.
    let number = unsafe { std::mem::transmute::<&cf::Type,&cf::Number>(&value) };
    number.to_f64().filter(|v| v.is_finite()).map(Some).ok_or_else(|| format!("Invalid scroll property [{stage}]."))
}

fn boolean(value:&cf::Type) -> Result<bool,String> {
    if value.get_type_id() != cf::Boolean::type_id() { return Err("Invalid enabled attribute.".into()); }
    Ok(value.equal(cf::Boolean::value_true()))
}

fn enabled(el:&UiElement) -> Result<Option<bool>,String> {
    match el.attr_value(ax::attr::enabled()) {
        Ok(value) => boolean(&value).map(Some),
        Err(e) if e == ax::err::ATTR_UNSUPPORTED => Ok(None),
        Err(e) => Err(ax_error("enabled-read",e)),
    }
}

fn page_buttons(el:&UiElement,t:&Target,down:bool) -> Result<Vec<Page<(Element,PageEvidence)>>,String> {
    let children = match el.children() {
        Ok(children) => children,
        Err(e) if e == ax::err::ATTR_UNSUPPORTED => return Ok(Vec::new()),
        Err(e) => return Err(ax_error("scroll-children",e)),
    };
    if children.len() > 32 { return Err("Too many scroll controls.".into()); }
    let mut pages = Vec::new();
    for child in children.iter() {
        child.set_messaging_timeout_secs(0.25).map_err(|e| ax_error("child-timeout",e))?;
        if child.pid().map_err(|e| ax_error("child-pid",e))? != t.pid || id(child)? != t.window_id
            || !child.parent().map_err(|e| ax_error("child-parent",e))?.equal(el) {
            return Err("Scroll child changed owner.".into());
        }
        let (role,_) = check(child)?;
        let subrole = match child.attr_value(ax::attr::subrole()) {
            Ok(v) => as_string(&v).ok_or("Invalid scroll child subrole.")?,
            Err(e) if e == ax::err::ATTR_UNSUPPORTED || e == ax::err::NO_VALUE => String::new(),
            Err(e) => return Err(ax_error("child-subrole",e)),
        };
        if !requested_page(&role,&subrole,down) { continue; }
        let actions = child.actions().map_err(|e| ax_error("child-actions",e))?;
        if !actions.iter().any(|a| a.equal(ax::action::press())) {
            return Err("Scroll page does not advertise press.".into());
        }
        let attrs = child.attrs().map_err(|e| ax_error("page-attributes",e))?;
        let listed = attrs.iter().any(|a| a.equal(ax::attr::enabled()));
        let evidence = page_evidence(listed,enabled(child))?;
        #[cfg(all(debug_assertions,feature="assist-fixture"))]
        eprintln!("scroll page {subrole} AXPress evidence={evidence:?}");
        pages.push(Page{id:(Element(child.retained()),evidence),down});
    }
    Ok(pages)
}

fn plan_scroll(el:&UiElement, t:&Target, dy:i32) -> Result<Plan<(Element,PageEvidence)>,String> {
    let min = number(el,ax::attr::min_value(),"scroll-min");
    let max = number(el,ax::attr::max_value(),"scroll-max");
    let value = number(el,ax::attr::value(),"scroll-position");
    let actions = el.actions().map_err(|e| ax_error("scroll-actions",e))?;
    let writable = el.is_settable(ax::attr::value()).map_err(|e| ax_error("scroll-writable",e))?;
    let increment = actions.iter().any(|a| a.equal(ax::action::increment()));
    let decrement = actions.iter().any(|a| a.equal(ax::action::decrement()));
    #[cfg(all(debug_assertions,feature="assist-fixture"))]
    eprintln!("AXVerticalScrollBar role=AXScrollBar writable={writable} min={min:?} max={max:?} value={value:?} actions={:?}",actions.iter().map(|a|a.to_string()).collect::<Vec<_>>());
    let bar = Bar {
        bounds:bounds(min,max)?,
        value:value?.ok_or("Scroll position unavailable.")?,
        writable,increment,decrement,
    };
    bar.plan(dy,|down| page_buttons(el,t,down))
}

pub(super) fn resolve(t:&Target, mode:Mode, action:&Action) -> Result<Recipient,String> {
    let mut recipient = locate(t,mode,action)?;
    if let Action::Scroll{dy} = action {
        recipient.identity.scroll = Some(plan_scroll(&recipient.el,t,*dy)?);
    }
    Ok(recipient)
}

// Read-only hit testing must also work after reaching the end of a scroll area.
fn locate(t:&Target, mode:Mode, action:&Action) -> Result<Recipient,String> {
    let app = UiElement::with_app_pid(t.pid);
    app.set_messaging_timeout_secs(0.25).map_err(|e| ax_error("hit-timeout",e))?;
    let hit = |x,y| -> Result<arc::R<UiElement>,String> {
        let (x,y) = point(t,x,y)?;
        let owner = if mode == Mode::Drive { UiElement::sys_wide() } else { app.clone() };
        let el = owner.element_at_pos(x,y).map_err(|e| ax_error("hit",e))?;
        if el.pid().map_err(|e| ax_error("hit-pid",e))? != t.pid { return Err("Different app at point [hit-owner].".into()); }
        if id(&el)? != t.window_id { return Err("Different window at point [hit-window].".into()); }
        Ok(el)
    };
    let el = match action {
        Action::Click{x,y} => hit(*x,*y)?,
        Action::Type{text} if single_line(text) => app.focused_ui_element().map_err(|e| ax_error("type-field",e))?,
        Action::Scroll{dy} if (1..=2000).contains(&dy.unsigned_abs()) => {
            let mut child = hit(0.5,0.5)?;
            let mut bar = None;
            for _ in 0..12 {
                bar = element(&child,ax::attr::vertical_scroll_bar());
                if bar.is_some() { break; }
                child = child.parent().map_err(|_| "No scroll area at the window center.")?;
            }
            bar.ok_or("No accessible scroll bar at the window center.")?
        }
        _ => return Err("Only click, single-line text and scrolling are supported.".into()),
    };
    el.set_messaging_timeout_secs(0.25).map_err(|e| ax_error("control-timeout",e))?;
    if el.pid().map_err(|e| ax_error("control-pid",e))? != t.pid { return Err("Control app changed [owner].".into()); }
    if id(&el)? != t.window_id { return Err("Control window changed [control-window].".into()); }
    if enabled(&el)? != Some(true) { return Err("Control disabled [disabled].".into()); }
    let (role,label) = check(&el)?;
    if matches!(action, Action::Type{..}) && (!matches!(role.as_str(), "AXTextField"|"AXTextArea"|"AXComboBox")
        || !el.is_settable(ax::attr::selected_text()).unwrap_or(false)) {
        return Err("Focus an editable, non-sensitive text field.".into());
    }
    if matches!(action, Action::Scroll{..}) && role != "AXScrollBar" { return Err("Invalid scroll control.".into()); }
    let frame = el.frame().map_err(|e| ax_error("frame-read",e))?.cg_rect().ok_or("Unexpected bounds [frame-type].")?;
    let identifier = string(&el,ax::attr::id()).unwrap_or_default();
    if !label.is_empty() && (!single_line(&label) || label.len() > 160) { return Err("Unsupported control label.".into()); }
    let label = if label.is_empty() { String::new() } else { format!("{role} {label}") };
    Ok(Recipient {identity:Identity {label,frame,identifier,scroll:None,element:Element(el.clone())},el})
}

impl Recipient {
    pub fn is_focused(&self, focus:&Focus) -> bool {
        focus.2.as_ref() == Some(&self.identity.element)
    }

    pub fn require_unique(&self, focus:&Focus) -> Result<(),String> {
        let window = &focus.1.0;
        if string(window,ax::attr::subrole()).as_deref() != Some("AXStandardWindow") {
            return Err("Routines require a standard window.".into());
        }
        let mut stack = vec![window.clone()];
        let mut labels = Vec::new();
        let mut found = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while let Some(node) = stack.pop() {
            if labels.len() >= 512 || std::time::Instant::now() >= deadline { return Err("Window tree too large or slow.".into()); }
            let (role,name) = check(&node)?;
            if matches!(role.as_str(),"AXSheet"|"AXDialog"|"AXPopover") { return Err("Unexpected dialog.".into()); }
            found |= node.equal(&self.el);
            labels.push(format!("{role} {name}"));
            if node.attrs().map_err(|e| ax_error("tree-attrs",e))?.iter().any(|a| a.equal(ax::attr::children())) {
                let children = node.children().map_err(|e| ax_error("tree-children",e))?;
                if children.len() + stack.len() > 512 { return Err("Too many controls.".into()); }
                stack.extend(children.iter().map(|child| child.retained()));
            }
        }
        if found && super::gate::unique_label(&self.identity.label,labels.iter().map(String::as_str)) {
            Ok(())
        } else {
            Err("Control label is missing or ambiguous.".into())
        }
    }

    pub fn send(&mut self, action:&Action, control:&super::Control, focus_before:&Focus, at:std::time::Instant) -> Result<(),String> {
        match action {
            Action::Type{text} => self.el.set_attr(ax::attr::selected_text(), &cf::String::from_str(text)),
            Action::Click{..} => self.el.perform_action(ax::action::press()),
            Action::Scroll{..} => {
                #[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
                super::fixture::check_scroll_recipient(&self.identity);
                let plan = self.identity.scroll.take().ok_or("Missing verified scroll operation.")?;
                let mut sender = self.el.clone();
                let plan_bounds = plan.bounds();
                let start = std::time::Instant::now();
                let active = || control.active() && at.elapsed() <= std::time::Duration::from_secs(40);
                let check = || {
                    if active() && start.elapsed() < super::scroll::LIMIT { Ok(()) }
                    else { Err("Scroll observation cancelled or expired.".to_string()) }
                };
                let verify = || {
                    control.check()?;
                    check()?;
                    if !gate::same_focus(focus_before,&focus(&control.target,control.mode)?) {
                        return Err("Focus changed during scroll.".into());
                    }
                    check()?;
                    // take() consumed the one-shot plan, so only stable fields remain.
                    if locate(&control.target,control.mode,action)?.identity != self.identity {
                        return Err("Scroll recipient changed.".into());
                    }
                    check()?;
                    let min = number(&self.el,ax::attr::min_value(),"scroll-min")?;
                    check()?;
                    let max = number(&self.el,ax::attr::max_value(),"scroll-max")?;
                    if bounds(Ok(min),Ok(max))? != plan_bounds {
                        return Err("Scroll range changed.".into());
                    }
                    Ok(())
                };
                return plan.apply(|operation| {
                    #[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
                    super::fixture::mark_dispatch();
                    let result = match operation {
                        Operation::Page((child,_)) => child.0.perform_action(ax::action::press()),
                        Operation::Set(value) => sender.set_attr(ax::attr::value(), &cf::Number::from_f64(value)),
                        Operation::Increment => sender.perform_action(ax::action::increment()),
                        Operation::Decrement => sender.perform_action(ax::action::decrement()),
                    };
                    let status = result.err().map_or(0,|e| e.0.get());
                    #[cfg(all(debug_assertions,feature="assist-fixture"))]
                    eprintln!("scroll status={status}");
                    status
                },|| {
                    let readback = number(&self.el,ax::attr::value(),"scroll-readback");
                    #[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
                    super::fixture::mark_readback();
                    #[cfg(all(debug_assertions,feature="assist-fixture"))]
                    eprintln!("scroll readback={readback:?}");
                    readback.ok().flatten()
                },active,verify,|| start.elapsed(),std::thread::park_timeout);
            }
            _ => return Err("Action unsupported.".into()),
        }.map_err(|e| format!("The app did not confirm the action [AX {}]. Check the window before continuing.",e.0.get()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enabled_requires_boolean_not_numeric_truthiness() {
        assert_eq!(boolean(cf::Boolean::value_true()),Ok(true));
        assert_eq!(boolean(cf::Boolean::value_false()),Ok(false));
        assert!(boolean(&cf::Number::from_f64(1.)).is_err());
    }

    #[test]
    fn sensitive_roles_and_labels_are_manual() {
        assert!(!safe("AXTextField","AXSecureTextField",""));
        assert!(!safe("AXTextArea","","Terminal"));
        assert!(!safe("AXTextField","","Password"));
        assert!(safe("AXTextField","","Search"));
    }
}

#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
impl Element {
    pub(super) fn belongs_to_fixture(&self,pid:i32,window_id:u32) -> bool {
        self.0.pid().ok() == Some(pid) && id(&self.0).ok() == Some(window_id)
            && string(&self.0,ax::attr::role()).as_deref() == Some("AXTextField")
    }
}

#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
impl Recipient {
    pub(super) fn fixture_bar(&self, t:&Target, geo:&[f64]) -> f64 {
        assert!(self.identity.scroll.is_some() && self.el.pid().unwrap() == t.pid);
        assert_eq!(id(&self.el).unwrap(), t.window_id);
        let frame = self.el.frame().unwrap().cg_rect().unwrap();
        let raw = [frame.origin.x,frame.origin.y,frame.size.width,frame.size.height];
        let pos = self.el.pos().ok().and_then(|v| v.cg_point());
        let size = self.el.size().ok().and_then(|v| v.cg_size());
        eprintln!("fixture AXFrame={raw:?} AXPosition={pos:?} AXSize={size:?}");
        assert_eq!(frame,self.identity.frame);
        let pos = pos.expect("Missing fixture AXPosition");
        let size = size.expect("Missing fixture AXSize");
        let area = self.el.parent().unwrap();
        assert_eq!(area.pid().unwrap(),t.pid);
        assert_eq!(id(&area).unwrap(),t.window_id);
        let area_id = string(&area,ax::attr::id());
        let linked = Element(element(&area,ax::attr::vertical_scroll_bar()).unwrap());
        let bar_id = string(&self.el,ax::attr::id());
        let ids = (bar_id.as_deref(),area_id.as_deref(),self.identity.identifier.as_str());
        let owner = (t.pid,t.window_id);
        eprintln!("fixture bar ID={} area ID={} direct link={}",
            ids.0 == Some(format!("assist-bar-{}-{}",t.pid,t.window_id).as_str()),
            ids.1 == Some(format!("assist-area-{}-{}",t.pid,t.window_id).as_str()),
            linked == self.identity.element);
        assert!(super::fixture::bar_matches(owner,ids,(&self.identity.element,&linked),geo[6],
            geo[..4].try_into().unwrap(),[geo[7..11].try_into().unwrap(),geo[11..15].try_into().unwrap(),
            geo[15..19].try_into().unwrap()],[raw,[pos.x,pos.y,size.width,size.height]]),
            "Fixture scrollbar identity or geometry mismatch");
        number(&self.el,ax::attr::value(),"fixture-bar").unwrap().unwrap()
    }
}
