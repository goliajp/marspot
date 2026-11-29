//! A measurement run by hand.

use super::*;

/// How long bash takes from Enter to the command's exec, as a thread
/// that does nothing but look sees it, and how long that thread was
/// kept from looking. Prints the distribution; asserts nothing.
#[test]
#[ignore = "a measurement, run by hand"]
fn measure_bash_from_enter_to_exec() {
    let _env = test_pane_env("/bin/bash");
    let mut s = shell(0xED);
    let (master, bash) = s.tty();
    let (mut to_front, mut to_exec, mut gaps) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..200 {
        let enter = Instant::now();
        s.write(b"/bin/sleep 0.02\r").unwrap();
        let (mut front_at, mut exec_at, mut last) = (None, None, enter);
        while exec_at.is_none() && enter.elapsed() < Duration::from_secs(5) {
            // SAFETY: tcgetpgrp on the pty master of this test's pane.
            let front = unsafe { libc::tcgetpgrp(master) };
            let now = Instant::now();
            gaps.push(now.duration_since(last));
            last = now;
            if front > 0 && front != bash {
                front_at.get_or_insert(now);
                if !super::super::exits::not_execed(front) {
                    exec_at = Some(now);
                }
            }
        }
        if let (Some(f), Some(e)) = (front_at, exec_at) {
            to_front.push(f.duration_since(enter));
            to_exec.push(e.duration_since(enter));
        }
        assert!(pump_until(&mut s, at_prompt), "the prompt came back:\n{}", screen(&s));
    }
    let line = |name: &str, v: &mut Vec<Duration>| {
        v.sort();
        let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize].as_micros();
        println!(
            "MEASURED {name}: n={} p10={} p50={} p90={} p99={} max={} us",
            v.len(), at(0.1), at(0.5), at(0.9), at(0.99), at(1.0)
        );
    };
    line("enter to the command in front", &mut to_front);
    line("enter to the command's exec", &mut to_exec);
    line("between two looks", &mut gaps);
    let mut load = [0f64; 1];
    // SAFETY: room for the one average asked for.
    unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    println!("MEASURED load1 {:.2}", load[0]);
}
