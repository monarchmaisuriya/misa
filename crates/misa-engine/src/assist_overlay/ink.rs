use super::*;
use crate::assist::Drawing;
use objc2_foundation::NSArray;

#[derive(Default)]
struct Scene {
    drawings: Vec<Drawing>,
    pointer: Option<NSPoint>,
    from: Option<NSPoint>,
    since: Option<Instant>,
    reduced: bool,
    hint: &'static str,
}

impl Scene {
    fn position(&self,age:f64) -> (NSPoint,f64) {
        let (x,y)=geometry::rest(age,self.reduced);
        let Some(end)=self.pointer else {return (NSPoint::new(x,y),0.)};
        let Some(start)=self.from else {return (end,0.)};
        let (x,y,angle)=geometry::flight((start.x,start.y),(end.x,end.y),age);
        (NSPoint::new(x,y),angle)
    }

    fn elapsed(&self)->f64 {
        self.since.map_or(0.,|t|t.elapsed().as_secs_f64())
    }
}

define_class!(
    // SAFETY: the view and scene are confined to the AppKit main thread.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Scene>]
    struct AssistInk;

    impl AssistInk {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _rect:NSRect) {
            let scene=self.ivars().borrow();
            for shape in &scene.drawings { draw_shape(shape,self.bounds().size); }
            if scene.pointer.is_some() || !scene.hint.is_empty() {
                let age=scene.elapsed();
                let (p,angle)=scene.position(age);
                let accent=NSColor::colorWithSRGBRed_green_blue_alpha(1.,0.385,0.2,1.);
                if scene.from.is_some() && age<1.5 {
                    for i in (1..=12).rev() {
                        let past=age-i as f64*0.022;
                        if past<0. {continue}
                        let (q,_)=scene.position(past);
                        if q==p {continue}
                        let weight=1.-i as f64/13.;
                        let r=4.*weight;
                        accent.colorWithAlphaComponent(0.6*weight).setFill();
                        NSBezierPath::bezierPathWithOvalInRect(frame(q.x-r,q.y-r,2.*r,2.*r)).fill();
                    }
                }
                let tip=NSBezierPath::bezierPath();
                tip.moveToPoint(p);
                let (sin,cos)=angle.sin_cos();
                for (x,y) in [(25.,-10.),(13.,-14.),(9.,-25.)] {
                    tip.lineToPoint(NSPoint::new(p.x+x*cos-y*sin,p.y+x*sin+y*cos));
                }
                tip.closePath();
                accent.setFill();
                tip.fill();
                NSColor::whiteColor().setStroke();
                tip.setLineWidth(1.5);
                tip.stroke();
            }
        }
    }
);

fn local(size:NSSize,p:&assist::Point) -> Option<NSPoint> {
    geometry::map((0.,0.,size.width,size.height),p.x,p.y).map(|(x,y)|NSPoint::new(x,size.height-y))
}

fn draw_shape(shape:&Drawing,size:NSSize) {
    let mut points=shape.points.iter().filter_map(|p|local(size,p));
    let Some(a)=points.next() else {return};
    let Some(b)=points.next() else {return};
    let rect=frame(a.x.min(b.x),a.y.min(b.y),(a.x-b.x).abs(),(a.y-b.y).abs());
    let path=match shape.kind.as_str() {
        "circle"|"ellipse"=>NSBezierPath::bezierPathWithOvalInRect(rect),
        "fill"|"rect"|"platter"=>NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect,6.,6.),
        "arc"=>{
            let path=NSBezierPath::bezierPath();
            path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle(a,(a.x-b.x).hypot(a.y-b.y),0.,180.);
            path
        }
        "line"|"ink"|"polyline"=>{
            let path=NSBezierPath::bezierPath();
            path.moveToPoint(a);
            path.lineToPoint(b);
            for p in points {path.lineToPoint(p);}
            path
        }
        _=>return,
    };
    let color=NSColor::systemOrangeColor();
    if matches!(shape.kind.as_str(),"fill"|"platter") {
        color.colorWithAlphaComponent(0.38).setFill();
        path.fill();
    }
    NSColor::blackColor().colorWithAlphaComponent(0.3).setStroke();
    path.setLineWidth(5.5);
    path.stroke();
    color.setStroke();
    path.setLineWidth(3.);
    path.stroke();
}

pub(super) struct Canvas {
    window:Retained<NSPanel>,
    view:Retained<AssistInk>,
}

impl Drop for Canvas {
    fn drop(&mut self) { self.window.orderOut(None); }
}

pub(super) fn update(slot:&mut Option<Canvas>,state:&State,height:f64,visible:NSRect,reduced:bool,mtm:MainThreadMarker) {
    let rect=if let Some(target)=&state.target {
        let w=target.width as f64;
        let h=target.height as f64;
        frame(target.x as f64,height-target.y as f64-h,w,h)
    } else if state.provider=="demo" {
        frame(visible.mid().x-260.,visible.mid().y-150.,520.,300.)
    } else {slot.take();return};
    let idle=state.drawings.is_empty() && state.pointer.is_none();
    if idle && (state.pending.is_some() || rect.size.width<240. || rect.size.height<80. || !state.screen) {slot.take();return}
    if slot.as_ref().is_some_and(|c|c.window.frame()!=rect) { slot.take(); }
    let canvas=slot.get_or_insert_with(||{
        let canvas=Canvas::new(mtm,rect);
        canvas.window.orderFrontRegardless();
        canvas
    });
    canvas.refresh(state,reduced,mtm);
}

impl Canvas {
    fn new(mtm:MainThreadMarker,rect:NSRect)->Self {
        let window=panel(mtm,rect,true);
        let view=AssistInk::alloc(mtm).set_ivars(RefCell::default());
        let area=frame(0.,0.,rect.size.width,rect.size.height);
        // SAFETY: NSView's designated initializer receives the panel's local bounds.
        let view:Retained<AssistInk>=unsafe {msg_send![super(view),initWithFrame:area]};
        window.setContentView(Some(&view));
        Canvas{window,view}
    }

    fn refresh(&self,state:&State,reduced:bool,mtm:MainThreadMarker) {
        let rect=self.view.bounds();
        let idle=state.drawings.is_empty() && state.pointer.is_none();
        let mut scene=self.view.ivars().borrow_mut();
        let hint=if !idle {""} else if state.live {"Live · Guide only"} else {"Stop ends this session"};
        if scene.drawings!=state.drawings || scene.hint!=hint {
            scene.hint=hint;
            scene.drawings.clone_from(&state.drawings);
            self.view.setSubviews(&NSArray::new());
            if !hint.is_empty() {
                backdrop(&self.view,frame(60.,18.,162.,32.),16.,mtm);
                let text=label(&self.view,frame(72.,25.,142.,18.),12.,mtm);
                text.setStringValue(&NSString::from_str(hint));
            }
            for item in &scene.drawings {
                if item.label.is_empty() {continue}
                let Some(p)=item.points.first().and_then(|p|local(rect.size,p)) else {continue};
                let width=240f64.min(rect.size.width);
                let x=p.x.min(rect.size.width-width);
                let y=(p.y+6.).min(rect.size.height-28.);
                let text=label(&self.view,frame(x,y,width,28.),13.,mtm);
                text.setStringValue(&NSString::from_str(&item.label));
                text.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
                text.setDrawsBackground(true);
            }
        }
        let pointer=state.pointer.as_ref().and_then(|p|local(rect.size,p));
        if scene.pointer!=pointer || scene.reduced!=reduced || scene.since.is_none() {
            scene.from=if reduced || pointer.is_none() {None} else {Some(scene.position(scene.elapsed()).0)};
            scene.reduced=reduced;
            scene.pointer=pointer;
            scene.since=Some(Instant::now());
        }
        drop(scene);
        self.view.setNeedsDisplay(true);
    }
}

#[cfg(all(feature="assist-fixture",debug_assertions))]
pub fn test_motion(mtm:MainThreadMarker) -> [Vec<u8>;2] {
    let canvas=Canvas::new(mtm,frame(0.,0.,420.,210.));
    assert!(canvas.window.ignoresMouseEvents());
    assert!(canvas.window.level()<NSPopUpMenuWindowLevel);
    let preview=|| canvas.view.dataWithPDFInsideRect(canvas.view.bounds()).to_vec();
    let mut state=State{screen:true,live:true,..Default::default()};
    canvas.refresh(&state,false,mtm);
    assert_eq!(canvas.view.subviews().count(),2);
    let idle=preview();
    state.pointer=Some(assist::Point{x:0.86,y:0.52});
    canvas.refresh(&state,false,mtm);
    assert_eq!(canvas.view.subviews().count(),0);
    canvas.view.ivars().borrow_mut().since=Some(Instant::now()-Duration::from_millis(275));
    let flight=preview();
    canvas.refresh(&state,true,mtm);
    let scene=canvas.view.ivars().borrow();
    assert!(scene.from.is_none());
    assert_eq!(scene.position(0.).0,scene.pointer.unwrap());
    assert!(!canvas.window.isVisible());
    [idle,flight]
}
