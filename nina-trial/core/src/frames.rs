//! Writes simulated camera frames (FITS) for the rehearsal in NINA:
//! frames <folder> <count>
use brightcal_core::star_sim::World;
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (dir, n) = (a[1].clone(), a[2].parse::<u32>().unwrap());
    let mut w = World::new(11);
    // the size of the real camera, 26 megapixels
    (w.w, w.h) = (6224, 4168);
    (w.ra, w.dec) = w.target;
    w.air = 0.5;
    w.focuser = (w.best_focus + 100.0 / w.px_per_step) as i32;
    // off the middle, so that a crop has to land in the right place
    w.dec += 700.0 / 3600.0;
    for i in 0..n {
        let r = w.shoot(None, 1, 0.5);
        let mut h = String::new();
        for c in ["SIMPLE  =                    T".into(), "BITPIX  =                   16".into(), "NAXIS   =                    2".into(), format!("NAXIS1  = {:>20}", r.w), format!("NAXIS2  = {:>20}", r.h), "BZERO   =                32768".into(), "BSCALE  =                    1".into(), "ROWORDER= 'TOP-DOWN'".into(), "END".to_string()] {
            h += &format!("{c:<80}");
        }
        let mut b = format!("{h:<2880}").into_bytes();
        b.extend(r.data.iter().flat_map(|v| ((*v as i32 - 32768) as i16).to_be_bytes()));
        b.resize(b.len().div_ceil(2880) * 2880, 0);
        std::fs::File::create(format!("{dir}/ring_{i:02}.fits")).unwrap().write_all(&b).unwrap();
        // what the app itself reads from the same frame
        let o = brightcal_core::frame(&mut Default::default(), r.data, r.w, r.h, 65535, 50.0, 1);
        println!("frame {i}: star at {:.1}, {:.1}, radius {:.1}, offset {:.2} %", o.x, o.y, o.r, o.off);
    }
}
