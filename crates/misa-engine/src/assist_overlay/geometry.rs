#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_signed_window_and_reject_invalid_points() {
        let rect = (-1200., -250., 600., 400.);
        assert_eq!(map(rect, 0.5, 0.25), Some((-900., -150.)));
        for x in [f64::NAN, -0.1, 1.01] { assert_eq!(map(rect, x, 0.), None); }
    }
}

pub(crate) fn map((left, top, w, h): (f64, f64, f64, f64), x: f64, y: f64) -> Option<(f64, f64)> {
    ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) && w > 0. && h > 0.)
        .then(|| (left + w * x, top + h * y))
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    #[test]
    fn activity_requires_listening_and_motion_permission() {
        assert_eq!(wave(2,false,0.),20.);
        assert!(wave(2,true,0.) > 20.);
        assert_ne!(wave(2,true,0.),wave(2,true,0.1));
        assert_eq!(rest(0.,true),rest(0.9,true));
        assert_ne!(rest(0.,false),rest(0.9,false));
    }

    #[test]
    fn flight_arcs_and_tilts_then_lands_exactly() {
        let at=|t| flight((0.,0.),(900.,0.),t);
        assert_eq!(at(0.),(0.,0.,0.));
        let (x,y,angle)=at(0.5);
        assert_eq!((x,y),(450.,110.));
        assert!(angle>0. && angle<=40f64.to_radians());
        assert_eq!(at(1.2),(900.,0.,0.));
    }
}

pub(crate) fn wave(i:usize,active:bool,seconds:f64)->f64 {
    let idle=[5.,13.,20.,9.,15.,5.][i];
    if active {idle+5.+5.*(seconds*8.+i as f64).sin()} else {idle}
}

pub(crate) fn rest(seconds:f64,reduced:bool)->(f64,f64) {
    let bounce=if reduced {0.} else {2.*(seconds*std::f64::consts::TAU/3.6).sin()};
    (24.,48.+bounce)
}

pub(crate) fn flight((x,y):(f64,f64),end:(f64,f64),seconds:f64)->(f64,f64,f64) {
    let (dx,dy)=(end.0-x,end.1-y);
    let distance=dx.hypot(dy);
    let t=(seconds/(distance/900.).clamp(0.55,1.2)).clamp(0.,1.);
    if t==1. {return (end.0,end.1,0.)}
    let progress=t*t*(3.-2.*t);
    let bend=4.*progress*(1.-progress);
    let angle=40f64.to_radians()*bend*dx/distance.max(1.);
    (x+dx*progress,y+dy*progress+(distance*0.22).min(110.)*bend,angle)
}
