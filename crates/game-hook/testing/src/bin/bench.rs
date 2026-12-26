//! What recording costs the game, and a recorder to be killed by the tests.
//!
//! `hook-bench` compares, `hook-bench record <window>` records until it is stopped.

use cliper_game_hook::{Hook, State};
use cliper_hook_testing::*;
use std::thread::sleep;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "record") {
        return record(args[2].parse().unwrap());
    }
    // The adapter is only known once the hook has told.
    let probe = Game::start("fps=60");
    let mut hook = Hook::start(probe.window, 60, dll(), included());
    let State::Ready { adapter, .. } = settle(&mut hook, 15) else { panic!("{:?}", hook.state()) };
    drop(hook);
    drop(probe);
    let mut gpu = gpu(adapter);
    let kinds = [("limited by the CPU, about 200 fps", "cpu=4700"), ("limited by the graphics chip", "load=400")];
    for (name, options) in kinds {
        let mut g = Game::start(&format!("core width=1920 height=1080 {options}"));
        sleep(Duration::from_millis(500));
        let mut all = [const { Vec::new() }; 2];
        // Taking turns, so that other programs disturb both alike.
        for _ in 0..7 {
            for (way, results) in all.iter_mut().enumerate() {
                results.push(run(way == 1, &mut g, &mut gpu));
            }
        }
        println!("{name}");
        for (way, results) in ["no recording", "hook"].iter().zip(&mut all) {
            results.sort_by(|a, b| a.0.fps.total_cmp(&b.0.fps));
            let (s, pictures) = results[results.len() / 2];
            println!("  {way:<12} {:7.1} fps  {:.3} ms per picture  {pictures:4.1} recorded per second", s.fps, 1000.0 / s.fps);
        }
    }
}

/// Two seconds, after the hook has settled. Every recorded picture is copied once, like for an encoder.
fn run(hooked: bool, g: &mut Game, gpu: &mut Gpu) -> (Stats, f64) {
    const SECS: f64 = 2.0;
    let mut hook = hooked.then(|| Hook::start(g.window, 60, dll(), included()));
    if let Some(h) = &mut hook {
        assert!(matches!(settle(h, 15), State::Ready { .. }), "{:?}", h.state());
    }
    let mut round = |secs| {
        let mut n = 0;
        tick(60, secs, || {
            let device = gpu.device.clone();
            if let Some(p) = hook.as_mut().and_then(|h| h.frame(&device).unwrap()) {
                gpu.copy(p.texture);
                n += 1;
            }
        });
        n
    };
    round(0.5);
    g.stats();
    let n = round(SECS);
    (g.stats(), n as f64 / SECS)
}

fn record(window: isize) {
    let mut hook = Hook::start(window, 60, dll(), included());
    let State::Ready { adapter, .. } = settle(&mut hook, 15) else { panic!("{:?}", hook.state()) };
    let gpu = gpu(adapter);
    println!("recording");
    loop {
        tick(60, 1.0, || drop(hook.frame(&gpu.device)));
    }
}
