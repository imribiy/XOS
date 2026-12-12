use std::path::Path;
use std::sync::atomic::AtomicBool;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let t = std::time::Instant::now();
    let last = std::cell::Cell::new(0u64);
    let r = xos_isobuild::isowrite::write_iso(Path::new(&a[1]), Path::new(&a[2]), a.get(3).map(|s| s.as_str()).unwrap_or("XOS_TEST"),
        &|d, tot| { if d / (1 << 30) != last.get() / (1 << 30) || d == tot { eprintln!("{} / {} MiB", d >> 20, tot >> 20); } last.set(d); }, &AtomicBool::new(false));
    println!("{:?} in {:?}", r, t.elapsed());
}
