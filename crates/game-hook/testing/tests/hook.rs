//! The hook against the stand-in. Run through `testing/run.sh`.

use cliper_hook_testing::*;
use cliper_game_hook::{find, Hook, Included, Reason, State};
use cliper_hook_link::{Link, Rule};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn ms(n: u64) {
    sleep(Duration::from_millis(n));
}

fn start(g: &Game) -> Hook {
    Hook::start(g.window, 60, dll(), included())
}

/// Starts recording and waits until pictures come.
fn ready(g: &Game) -> (Hook, Gpu) {
    let mut h = start(g);
    match settle(&mut h, 15) {
        State::Ready { adapter, .. } => (h, gpu(adapter)),
        other => panic!("{other:?}"),
    }
}

/// Records for a while, checks every picture completely and returns their numbers.
fn record(h: &mut Hook, gpu: &mut Gpu, secs: f64) -> Vec<u32> {
    let mut seen = Vec::new();
    tick(60, secs, || {
        let device = gpu.device.clone();
        if let Some(p) = h.frame(&device).unwrap() {
            let pixels = gpu.read(p.texture);
            assert_eq!((pixels.width as u32, pixels.height as u32), p.size);
            seen.push(pixels.number().unwrap());
        }
    });
    assert!(seen.windows(2).all(|w| w[1] > w[0]), "pictures out of order: {seen:?}");
    seen
}

/// Records the way Cliper does, with one copy on the chip, and returns the number of pictures.
/// Reading them back as `record` does can take longer than there is time when the chip is busy.
fn count(h: &mut Hook, gpu: &mut Gpu, secs: f64) -> usize {
    let mut n = 0;
    tick(60, secs, || {
        let device = gpu.device.clone();
        if let Some(p) = h.frame(&device).unwrap() {
            gpu.copy(p.texture);
            n += 1;
        }
    });
    n
}

/// Expects nearly every picture for a second, and then correct ones.
fn works(h: &mut Hook, gpu: &mut Gpu) {
    let n = count(h, gpu, 1.0);
    assert!(n >= 55, "only {n} of 60 pictures");
    assert!(!record(h, gpu, 0.5).is_empty());
}

fn wait_for(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < end, "waited in vain: {what}");
        ms(10);
    }
}

#[test]
fn delivers_correct_pictures() {
    for options in [
        "fps=200 state",
        "fps=200 state core",
        "fps=300 state core width=1920 height=1080",
        "fps=200 state core width=1283 height=721",
        "fps=200 state samples=4",
        "fps=200 state core samples=4",
        "fps=200 state core srgb",
        "fps=200 state srgb samples=4",
    ] {
        let mut g = Game::start(options);
        ms(300);
        g.stats();
        let (mut h, mut gpu) = ready(&g);
        let entering = g.stats();
        let n = record(&mut h, &mut gpu, 2.0).len();
        let s = g.stats();
        println!("{options}: {n} of 120, {:.0} fps, longest picture {:.1} ms while getting in and {:.1} ms after", s.fps, entering.worst_ms, s.worst_ms);
        assert!(n >= 116 && h.missed() == 0);
        assert_eq!(s.spoiled, 0, "the game's OpenGL state changed");
        drop(h);
        ms(100);
        assert_eq!(g.stats().spoiled, 0);
        assert!(g.quit());
    }
}

/// At 60 fps every single picture counts.
#[test]
fn misses_nothing_at_sixty() {
    let g = Game::start("fps=60 core width=1920 height=1080");
    let (mut h, mut gpu) = ready(&g);
    record(&mut h, &mut gpu, 0.5);
    let mut count = |name: &str, secs: f64, least: usize| {
        let seen = record(&mut h, &mut gpu, secs);
        let lost = (seen[seen.len() - 1] - seen[0] + 1) as usize - seen.len();
        println!("{name}: {} different pictures in {secs} s, {lost} of the game's pictures not recorded, {} left out", seen.len(), h.missed());
        assert!(seen.len() >= least);
    };
    count("as it comes", 10.0, 590);
    // The recorder's rhythm may lie anywhere in that of the game.
    for eighth in 1..=8 {
        sleep(Duration::from_micros(2083));
        count(&format!("shifted by {eighth}/8"), 3.0, 177);
    }
}

/// The chip is the bottleneck, so copies wait in line behind the game's own pictures.
#[test]
fn keeps_up_under_load_with_whole_pictures() {
    for load in [1500, 5000] {
        let mut g = Game::start(&format!("core width=1920 height=1080 load={load}"));
        let (mut h, mut gpu) = ready(&g);
        count(&mut h, &mut gpu, 0.5);
        g.stats();
        let rate = count(&mut h, &mut gpu, 3.0) as f64 / 3.0;
        let fps = g.stats().fps;
        // Reading every picture back takes longer than there is time, so this part is not about speed.
        let whole = record(&mut h, &mut gpu, 3.0).len();
        println!("game {fps:.0} fps, {rate:.0} pictures per second, {} left out; {whole} checked, all whole", h.missed());
        assert!(rate >= fps.min(60.0) * 0.9);
    }
}

#[test]
fn surplus_pictures_cost_almost_nothing() {
    let mut g = Game::start("fps=200 core");
    let mut h = Hook::start(g.window, 60, test_dll(), included());
    let State::Ready { adapter, .. } = settle(&mut h, 15) else { panic!("{:?}", h.state()) };
    let gpu = gpu(adapter);
    tick(60, 0.5, || drop(h.frame(&gpu.device)));
    // Mostly surplus calls, with the few pictures that fall due in between.
    let recording = g.measure(1_000_000);
    drop(h);
    ms(200);
    let idle = g.measure(1_000_000);
    println!("{recording:.0} ns per call while recording, {idle:.0} ns while nobody records");
    assert!(recording < 1000.0 && idle < 50.0);
}

#[test]
fn follows_the_window() {
    let mut g = Game::start("fps=200 core state");
    let (mut h, mut gpu) = ready(&g);
    works(&mut h, &mut gpu);
    for (w, height) in [(1920, 1080), (640, 361), (1280, 720)] {
        g.send(&format!("resize {w} {height}"));
        wait_for("the new size", 3, || {
            let _ = h.frame(&gpu.device);
            matches!(h.state(), State::Ready { size, .. } if size == (w, height))
        });
        works(&mut h, &mut gpu);
    }
    // A minimised window has no size.
    g.send("resize 0 0");
    ms(300);
    assert_eq!(record(&mut h, &mut gpu, 0.5).len(), 0);
    assert_eq!(h.state(), State::Starting);
    g.send("resize 1280 720");
    wait_for("the restored window", 3, || {
        let _ = h.frame(&gpu.device);
        matches!(h.state(), State::Ready { .. })
    });
    works(&mut h, &mut gpu);
    // Dragged by the mouse: a new size with every picture.
    for i in 0..100 {
        g.send(&format!("resize {} 720", 900 + i));
        ms(5);
    }
    wait_for("the size after dragging", 3, || {
        let _ = h.frame(&gpu.device);
        matches!(h.state(), State::Ready { size: (999, 720), .. })
    });
    works(&mut h, &mut gpu);
    assert_eq!(g.stats().spoiled, 0);
    drop(h);
    assert!(g.quit());
}

#[test]
fn survives_new_contexts() {
    for options in ["fps=200 state", "fps=200 core state"] {
        let mut g = Game::start(options);
        let (mut h, mut gpu) = ready(&g);
        for command in ["context", "context-current", "context-kept", "second", "second-first"] {
            g.send(command);
            wait_for("pictures of the new context", 5, || {
                let device = gpu.device.clone();
                h.frame(&device).unwrap().is_some()
            });
            ms(300);
            works(&mut h, &mut gpu);
            assert!(g.alive(), "{command}");
        }
        assert_eq!(g.stats().spoiled, 0);
        // The context goes while recording, and again after the recorder has left.
        g.send("context");
        drop(h);
        g.send("context");
        ms(200);
        assert!(g.quit());
    }
}

#[test]
fn copes_with_double_swaps_and_overlays() {
    for (options, later) in [("fps=200 core swaps=2", ""), ("fps=200 core swaps=2 load=400", ""), ("cpu=2000 core swaps=2 load=1500", ""), ("fps=200 core overlay=before", ""), ("fps=200 core", "overlay")] {
        let mut g = Game::start(options);
        let (mut h, mut gpu) = ready(&g);
        if !later.is_empty() {
            g.send(later);
        }
        works(&mut h, &mut gpu);
        let s = g.stats();
        assert_eq!(s.overlaid > 0, options.contains("overlay") || !later.is_empty(), "the other overlay still works");
        drop(h);
        let (mut h, mut gpu) = ready(&g);
        works(&mut h, &mut gpu);
        assert!(g.quit());
    }
}

/// Copies the stand-in to a folder of its own, which disappears afterwards.
fn with_copy(name: &str, extra: Option<&str>, test: impl FnOnce(&Path)) {
    let dir = std::env::temp_dir().join(format!("cliper-hook-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(standin(), dir.join(name)).unwrap();
    if let Some(e) = extra {
        std::fs::create_dir_all(dir.join(e)).unwrap();
    }
    test(&dir.join(name));
    // Windows needs a moment to let go of a program that has just ended.
    wait_for("the copy to be deleted", 5, || std::fs::remove_dir_all(&dir).is_ok());
}

fn starts_with(g: &Game, game: &Included) -> State {
    settle(&mut Hook::start(g.window, 60, dll(), game.clone()), 15)
}

#[test]
fn only_touches_included_games() {
    let g = Game::start("fps=60");
    let other = Included { programs: vec!["other.exe".into()], ..included() };
    let by_title = Included { titles: vec!["Another game".into()], ..included() };
    assert_eq!(find(g.window, &[]), Err(Reason::NotIncluded));
    assert_eq!(find(g.window, &[other.clone(), by_title.clone()]), Err(Reason::NotIncluded));
    assert_eq!(find(g.window, &[other.clone(), included()]), Ok(included()));
    for game in [&Included::default(), &other, &by_title] {
        assert_eq!(starts_with(&g, game), State::NotPossible(Reason::NotIncluded));
    }
    assert_eq!(settle(&mut Hook::start(0, 60, dll(), included()), 5), State::NotPossible(Reason::NotIncluded));
    assert_eq!(settle(&mut Hook::start(g.window, 60, "Z:\\missing.dll".into(), included()), 5), State::NotPossible(Reason::NoFile));
    assert!(!g.has_dll());
    assert!(matches!(starts_with(&g, &included()), State::Ready { .. }));
}

#[test]
fn minecraft_does_not_include_other_java_programs() {
    let minecraft = Included { name: "Minecraft".into(), programs: vec!["javaw.exe".into()], titles: vec!["Minecraft".into()], ..Default::default() };
    with_copy("javaw.exe", None, |java| {
        for (title, expected) in [("Minecraft*_1.21.4", true), ("Other_game", false), ("Lunar_Client_1.21", false), ("Badlion_Minecraft_Client", false)] {
            let g = Game::start_as(java, &format!("fps=60 title={title}"), &[]);
            assert_eq!(matches!(starts_with(&g, &minecraft), State::Ready { .. }), expected, "{title}");
            assert_eq!(g.has_dll(), expected, "{title}");
        }
    });
}

#[test]
fn asks_again_when_an_anti_cheat_is_found() {
    with_copy("cliper-standin.exe", Some("EasyAntiCheat"), |program| {
        let g = Game::start_as(program, "fps=60", &[]);
        assert_eq!(starts_with(&g, &included()), State::NotPossible(Reason::AntiCheat));
        assert!(!g.has_dll());
        let agreed = Included { anti_cheat: true, ..included() };
        assert!(matches!(starts_with(&g, &agreed), State::Ready { .. }));
    });
}

/// The DLL does not rely on the recorder. Here a wrong recorder brings it into a program whose entry
/// does not fit.
#[test]
fn the_dll_looks_for_itself() {
    use windows::core::{s, HSTRING};
    use windows::Win32::Foundation::{FreeLibrary, HWND, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::UI::WindowsAndMessaging::*;
    let g = Game::start("fps=60");
    let link = Link::create(g.child.id()).unwrap();
    assert!(link.rule.set(&Rule { program: "cliper-standin.exe".into(), title: "Another game".into(), ..Default::default() }));
    link.window.store(g.window as u64, std::sync::atomic::Ordering::Relaxed);
    link.session.store(7, std::sync::atomic::Ordering::Release);
    unsafe {
        let window = HWND(g.window as _);
        let module = LoadLibraryW(&HSTRING::from(dll().as_path())).unwrap();
        let entry = std::mem::transmute::<unsafe extern "system" fn() -> isize, HOOKPROC>(GetProcAddress(module, s!("cliper_message")).unwrap());
        let hook = SetWindowsHookExW(WH_GETMESSAGE, entry, Some(module.into()), GetWindowThreadProcessId(window, None)).unwrap();
        wait_for("the refusal", 5, || {
            PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0)).unwrap();
            link.trouble_of(7) == Some(Reason::NotIncluded)
        });
        UnhookWindowsHookEx(hook).unwrap();
        PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0)).unwrap();
        FreeLibrary(module).unwrap();
    }
    wait_for("the DLL to leave", 5, || !g.has_dll());
}

/// What the tests can do to the DLL must not be possible with the one people get.
#[test]
fn the_released_dll_has_no_test_parts() {
    let has = |file: std::path::PathBuf, text: &str| std::fs::read(file).unwrap().windows(text.len()).any(|w| w == text.as_bytes());
    for text in ["CLIPER_HOOK_BREAK", "cliper_measure"] {
        assert!(has(test_dll(), text) && !has(dll(), text), "{text}");
    }
    // The switch does nothing there.
    let g = Game::start_as(&standin(), "fps=200", &[("CLIPER_HOOK_BREAK", "panic")]);
    let (mut h, mut gpu) = ready(&g);
    works(&mut h, &mut gpu);
}

#[test]
fn recognises_other_ways_of_drawing() {
    // OpenGL is loaded, as in every program, but nothing comes through it.
    let g = Game::start("still");
    assert_eq!(settle(&mut start(&g), 15), State::NotPossible(Reason::NotOpenGl));
    // Windows' own OpenGL 1.1, as without a graphics driver.
    let mut g = Game::start("fps=60 software");
    assert_eq!(settle(&mut start(&g), 15), State::NotPossible(Reason::OldOpenGl));
    ms(200);
    assert!(g.stats().fps > 55.0 && g.quit());
}

#[test]
fn stops_for_good_after_an_error() {
    let breaking = |g: &Game| Hook::start(g.window, 60, test_dll(), included());
    for (step, reason) in [
        ("version", Reason::OldOpenGl),
        ("interop", Reason::NoInterop),
        ("open", Reason::NoInterop),
        ("register", Reason::NoInterop),
        ("copy", Reason::GlError),
        ("lock", Reason::GlError),
        ("panic", Reason::Broken),
    ] {
        let mut g = Game::start_as(&standin(), "fps=200 core state", &[("CLIPER_HOOK_BREAK", step)]);
        let mut h = breaking(&g);
        wait_for(step, 10, || h.state() == State::NotPossible(reason));
        assert_eq!(settle(&mut breaking(&g), 5), State::NotPossible(Reason::Busy));
        drop(h);
        h = breaking(&g);
        let again = Instant::now();
        assert_eq!(settle(&mut h, 5), State::NotPossible(reason), "{step} the second time");
        assert!(again.elapsed() < Duration::from_secs(1));
        g.stats();
        ms(500);
        let s = g.stats();
        assert!(s.fps > 195.0 && s.spoiled == 0, "{step}: {s:?}");
        assert!(g.quit(), "{step}");
    }
    // Without its number, the chip is found by its name.
    let g = Game::start_as(&standin(), "fps=200", &[("CLIPER_HOOK_BREAK", "luid")]);
    let mut h = breaking(&g);
    let State::Ready { adapter, .. } = settle(&mut h, 15) else { panic!("{:?}", h.state()) };
    let mut gpu = gpu(adapter);
    works(&mut h, &mut gpu);
}

#[test]
fn only_one_recorder_at_a_time() {
    let g = Game::start("fps=200");
    let (mut first, mut gpu) = ready(&g);
    let mut second = start(&g);
    assert_eq!(settle(&mut second, 5), State::NotPossible(Reason::Busy));
    works(&mut first, &mut gpu);
    drop(second);
    works(&mut first, &mut gpu);
    drop(first);
    let (mut third, mut gpu) = ready(&g);
    works(&mut third, &mut gpu);
}

#[test]
fn copes_with_hanging_programs() {
    let mut g = Game::start("fps=200 core");
    let (mut h, mut gpu) = ready(&g);
    // The game hangs.
    g.send("hang 3000");
    record(&mut h, &mut gpu, 3.2);
    works(&mut h, &mut gpu);
    // The recorder hangs, and the game sends it away.
    ms(8500);
    assert_eq!(h.state(), State::Ended);
    let (mut h, mut gpu) = {
        drop(h);
        ready(&g)
    };
    works(&mut h, &mut gpu);
    assert!(g.quit());
}

/// A cheap source of random waiting times.
fn random(seed: &mut u64, below: u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*seed >> 33) % below
}

#[test]
fn does_not_mind_a_killed_recorder() {
    let mut g = Game::start("fps=200 core state");
    // Never touched. When this one stalls as well, the computer was busy with something else.
    let mut other = Game::start("fps=200 core state");
    let bench = standin().with_file_name("hook-bench.exe");
    let mut seed = 1;
    let (mut memory, mut longest, mut disturbed) = (0, 0.0f64, 0);
    // The first start makes the Direct3D device, which may hold the game up once. Under load, a killed
    // recorder might not get that far.
    drop(ready(&g));
    g.stats();
    other.stats();
    for i in 0..60 {
        let mut r = Command::new(&bench).args(["record", &g.window.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        ms(random(&mut seed, 700));
        r.kill().unwrap();
        r.wait().unwrap();
        assert!(g.alive(), "round {i}");
        let s = g.stats();
        if i == 20 {
            memory = g.memory();
        }
        if other.stats().worst_ms > 25.0 {
            disturbed += 1;
        } else {
            longest = longest.max(s.worst_ms);
        }
    }
    let s = g.stats();
    println!("60 killed recorders: longest picture {longest:.1} ms, {disturbed} rounds not counted, {} KB more memory after 40 of them", (g.memory() as i64 - memory as i64) >> 10);
    assert!(longest < 40.0 && disturbed <= 5 && s.spoiled == 0);
    assert!(other.quit());
    let (mut h, mut gpu) = ready(&g);
    works(&mut h, &mut gpu);
    drop(h);
    assert!(g.quit());
}

#[test]
fn does_not_mind_a_killed_game() {
    let mut seed = 2;
    for i in 0..30 {
        let mut g = Game::start("fps=200 core");
        let mut h = start(&g);
        let mut gpu: Option<Gpu> = None;
        let end = Instant::now() + Duration::from_millis(random(&mut seed, 900));
        while Instant::now() < end {
            if let State::Ready { adapter, .. } = h.state() {
                let gpu = gpu.get_or_insert_with(|| cliper_hook_testing::gpu(adapter));
                let _ = h.frame(&gpu.device).unwrap();
            }
            ms(5);
        }
        match i % 3 {
            0 => g.send("crash"),
            1 => drop(g.child.kill()),
            _ => g.send("quit"),
        }
        let _ = g.child.wait();
        for _ in 0..50 {
            if let Some(gpu) = &gpu {
                let _ = h.frame(&gpu.device).unwrap();
            }
        }
        if gpu.is_some() {
            assert_eq!(h.state(), State::Ended);
        }
    }
}

/// Eight games at once, each started and stopped over and over for most of a minute.
#[test]
fn does_not_leak() {
    let secs = std::env::var("CLIPER_HOOK_SECS").map_or(45, |s| s.parse().unwrap());
    let run = |seed: u64| {
        let mut seed = seed;
        let mut g = Game::start("fps=120 core width=320 height=180");
        let device = {
            let (_, gpu) = ready(&g);
            gpu.device
        };
        let begin = Instant::now();
        let (mut starts, mut pictures, mut marks) = (0, 0, Vec::new());
        while begin.elapsed().as_secs() < secs {
            let mut h = start(&g);
            starts += 1;
            // Some stop before the first picture.
            let end = Instant::now() + Duration::from_millis(random(&mut seed, 300));
            while Instant::now() < end {
                pictures += h.frame(&device).unwrap().is_some() as u32;
                ms(4);
            }
            assert!(!matches!(h.state(), State::NotPossible(r) if r != Reason::Busy), "{:?}", h.state());
            drop(h);
            if starts % 50 == 0 {
                marks.push((g.memory() >> 10, g.handles()));
            }
        }
        assert!(g.alive());
        ms(300);
        let end = (g.memory() >> 10, g.handles());
        assert!(g.quit());
        (starts, pictures, marks, end)
    };
    let results: Vec<_> = std::thread::scope(|s| {
        let all: Vec<_> = (0..8).map(|i| s.spawn(move || run(i + 10))).collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let starts: u32 = results.iter().map(|r| r.0).sum();
    println!("{starts} starts and stops, {} pictures", results.iter().map(|r| r.1).sum::<u32>());
    for (_, _, marks, end) in &results {
        println!("  KB and handles: {marks:?}, at the end {end:?}");
        // The driver itself keeps a few KB per start.
        assert!(end.0 < marks[0].0 + 8 * 1024 && end.1 < marks[0].1 + 30, "the game grew");
    }
}
