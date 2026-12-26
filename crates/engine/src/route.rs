//! Chooses how the picture is taken, and checks by the result that it really shows the game.
//!
//! No route works everywhere. The best one sees nothing of a game that has the screen to itself,
//! and no program can tell that beforehand. So a picture that stands still or is empty raises a
//! doubt. A second route then looks at the game for a second, while the first one goes on
//! recording. Only if it sees what the first one does not show, that one is given up. This file
//! only decides; `engine/video.rs` does what it says.

use crate::clock::SECOND;
use crate::Error;

/// The ways to get the picture, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Route {
    /// A hidden window of our own in which Windows mirrors the game, see `mirror.rs`.
    Mirror,
    /// Desktop Duplication: the whole screen, also with games that have it to themselves. Windows
    /// draws every refresh of the screen a second time for it, which costs a small chip a lot.
    Duplication,
    /// The whole screen through Windows Graphics Capture, for rotated screens and for laptops whose
    /// two graphics chips prevent duplication. Windows 10 draws a yellow border around the screen.
    Screen,
}

impl Route {
    pub const ALL: [Route; 3] = [Route::Mirror, Route::Duplication, Route::Screen];

    pub fn name(self) -> &'static str {
        match self {
            Route::Mirror => "mirrored game",
            Route::Duplication => "screen duplication",
            Route::Screen => "screen capture",
        }
    }
}

/// How a game is shown. What was learned about the routes only holds as long as this is the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub window: Option<isize>,
    pub size: Option<(u32, u32)>,
    pub exclusive: bool,
}

/// How long the second route looks, from its first picture on. The route in use has a little more
/// time, because it may show everything a moment later.
const TRIAL: i64 = SECOND;
const LATER: i64 = SECOND / 4;
/// How often both pictures are compared in that time if the one in use is empty.
const LOOKS: u32 = 4;
/// How many new pictures in a second mean "it moves". Fewer raise a doubt.
const MOVING: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Doubt {
    /// Hardly any new pictures.
    Still,
    /// Nothing but one colour.
    Empty,
}

/// A second route looks at the game at the same time as the one in use.
struct Trial {
    doubt: Doubt,
    judge: Route,
    since: i64,
    /// When the judge's first picture came, and how many the route in use had shown by then.
    first: Option<(i64, u32)>,
    /// How often the judge saw the game move since then.
    moved: u32,
    /// How many closer looks there were, and how often only the route in use was empty.
    looks: u32,
    empty: u32,
}

#[derive(Clone)]
struct Refusal {
    route: Route,
    why: String,
    until: i64,
    times: u32,
}

/// What the route in use has shown so far.
struct Run {
    route: Route,
    first: Option<i64>,
    moved: u32,
    /// When the pictures were last counted, and how many there were.
    counted: (i64, u32),
    /// Whether the last keyframe showed more than one colour.
    full: Option<bool>,
}

pub struct Chooser {
    possible: Vec<Route>,
    scene: Scene,
    refusals: Vec<Refusal>,
    /// Scenes in which the mirror saw nothing. Alt-tab leaves them and comes back.
    blind: Vec<(Scene, Refusal)>,
    run: Option<Run>,
    trial: Option<Trial>,
    /// Routes that could not look at the game when they were asked, and when they may be again.
    no_judges: Vec<(Route, i64)>,
    /// No doubts before this time, and how long the next break will be.
    trust_until: i64,
    trust: i64,
    retry_at: i64,
    wait: i64,
    bad_starts: u32,
}

impl Default for Chooser {
    fn default() -> Chooser {
        Chooser {
            possible: Route::ALL.into(),
            scene: Scene::default(),
            refusals: Vec::new(),
            blind: Vec::new(),
            run: None,
            trial: None,
            no_judges: Vec::new(),
            trust_until: 0,
            trust: SECOND,
            retry_at: 0,
            wait: SECOND / 4,
            bad_starts: 0,
        }
    }
}

impl Chooser {
    /// Which routes this computer allows at all.
    pub fn allow(&mut self, possible: Vec<Route>) {
        self.possible = possible;
    }

    /// Points the routes at a game. Returns whether the picture has to be taken anew.
    pub fn aim(&mut self, scene: Scene, now: i64) -> bool {
        if scene == self.scene {
            return false;
        }
        let same_window = scene.window == self.scene.window;
        let (possible, blind) = (std::mem::take(&mut self.possible), std::mem::take(&mut self.blind));
        let run = self.run.take();
        let refusals = blind.iter().filter(|b| b.0 == scene).map(|b| b.1.clone()).collect();
        *self = Chooser { possible, blind, refusals, scene, ..Default::default() };
        self.run = run.filter(|r| same_window && self.best(now) == Some(r.route));
        self.run.is_none()
    }

    /// The best route that is not ruled out.
    fn best(&self, now: i64) -> Option<Route> {
        let refused = |r: Route| self.refusals.iter().any(|x| x.route == r && now < x.until);
        self.possible.iter().copied().find(|r| !refused(*r) && (*r != Route::Mirror || self.scene.window.is_some()))
    }

    /// The route to open now, or `None` if it is not yet time for another attempt.
    pub fn next(&self, now: i64) -> Option<Route> {
        self.best(now).filter(|_| now >= self.retry_at)
    }

    pub fn opened(&mut self, route: Route, now: i64) {
        self.run = Some(Run { route, first: None, moved: 0, counted: (now, 0), full: None });
    }

    /// Closed on purpose, for example by a pause.
    pub fn closed(&mut self) {
        (self.run, self.trial, self.retry_at) = (None, None, 0);
    }

    /// A route could not be opened. `for_now` means that only waiting helps, not another route.
    pub fn failed(&mut self, route: Route, e: &Error, for_now: bool, now: i64) {
        self.run = None;
        if !for_now {
            self.refuse(route, e.to_string(), now);
        }
        if for_now || self.best(now).is_none() {
            // Usually a change of the screen mode that is over in a moment. Start from the top then.
            self.refusals.retain(|r| r.until == i64::MAX);
            self.retry_at = now + self.wait;
            self.wait = (self.wait * 2).min(2 * SECOND);
        }
    }

    /// The source broke. Normal when a game changes the screen mode, but not again and again.
    pub fn lost(&mut self, e: &Error, now: i64) {
        self.trial = None;
        let Some(run) = self.run.take() else { return };
        self.retry_at = now + SECOND / 10;
        self.bad_starts = if run.first.is_some() { 0 } else { self.bad_starts + 1 };
        if self.bad_starts >= 3 {
            self.bad_starts = 0;
            self.refuse(run.route, e.to_string(), now);
        }
    }

    fn refuse(&mut self, route: Route, why: String, now: i64) {
        let times = self.refusals.iter().find(|r| r.route == route).map_or(0, |r| r.times);
        let pause = (10 * SECOND) << (2 * times).min(6);
        self.refusals.retain(|r| r.route != route);
        self.refusals.push(Refusal { route, why, until: now + pause, times: times + 1 });
    }

    /// A picture arrived. Returns true for the first one of a route: it should start a keyframe.
    pub fn picture(&mut self, moved: bool, now: i64) -> bool {
        let Some(run) = &mut self.run else { return false };
        run.moved += moved as u32;
        let first = run.first.is_none();
        if first {
            run.first = Some(now);
            self.wait = SECOND / 4;
        }
        first
    }

    /// The encoder finished a keyframe. A single colour needs next to no data.
    pub fn keyframe(&mut self, pts: i64, bytes: usize, size: (u32, u32)) {
        if let Some(run) = self.run.as_mut().filter(|r| r.first.is_some_and(|f| pts >= f)) {
            run.full = Some(bytes > (size.0 * size.1) as usize / 500);
        }
    }

    /// Judges the route in use. Returns true if it has to be closed because another one is next.
    ///
    /// `steady` means that the game is in front and stays where it is. A second route looks at the
    /// screen, and would see something else there otherwise.
    pub fn check(&mut self, steady: bool, now: i64) -> bool {
        let (best, judge) = (self.best(now), self.second(now));
        let Some(run) = &mut self.run else { return false };
        // A better route gets another try now and then, unless it is known to be blind.
        if best.is_some_and(|b| b < run.route) {
            self.run = None;
            return true;
        }
        if run.route != Route::Mirror || !steady {
            self.trial = None;
            return false;
        }
        let Some(trial) = &self.trial else {
            let doubt = run.doubt(now).filter(|_| now >= self.trust_until);
            if let (Some(doubt), Some(judge)) = (doubt, judge) {
                self.trial = Some(Trial { doubt, judge, since: now, first: None, moved: 0, looks: 0, empty: 0 });
            }
            return false;
        };
        match trial.verdict(run, now) {
            None => return false,
            Some(Ok(())) => {
                self.believe(now);
                return false;
            }
            Some(Err(why)) => {
                let blind = Refusal { route: Route::Mirror, why: why.into(), until: i64::MAX, times: 1 };
                self.refusals.retain(|r| r.route != Route::Mirror);
                self.refusals.push(blind.clone());
                self.blind.truncate(9);
                self.blind.insert(0, (self.scene.clone(), blind));
            }
        }
        (self.run, self.trial) = (None, None);
        true
    }

    /// Who can tell whether the mirror shows everything. A capture of the whole screen cannot tell
    /// a game in a window from what moves next to it, but there the mirror sees all games.
    fn second(&self, now: i64) -> Option<Route> {
        let fills_the_screen = self.scene.size.is_none();
        let unable = |r: Route| self.no_judges.iter().any(|n| n.0 == r && now < n.1);
        [Route::Duplication, Route::Screen]
            .into_iter()
            .filter(|r| self.possible.contains(r) && !unable(*r))
            .find(|r| *r == Route::Duplication || fills_the_screen)
    }

    /// The route that should look at the game right now, next to the one in use.
    pub fn judge(&self) -> Option<Route> {
        self.trial.as_ref().map(|t| t.judge)
    }

    /// It had a new picture. `moved` is the same as in `picture`.
    pub fn saw(&mut self, moved: bool, now: i64) {
        let Some(t) = &mut self.trial else { return };
        match t.first {
            Some((first, _)) => t.moved += (moved && now - first < TRIAL) as u32,
            None => t.first = Some((now, self.run.as_ref().map_or(0, |r| r.moved))),
        }
    }

    /// Whether it is time to compare the colours of both pictures as well.
    pub fn look_closer(&self, now: i64) -> bool {
        let due = |t: &Trial| t.first.is_some_and(|f| now - f.0 >= TRIAL * (t.looks as i64 + 1) / LOOKS as i64);
        self.trial.as_ref().is_some_and(|t| t.doubt == Doubt::Empty && t.looks < LOOKS && due(t))
    }

    /// The result of that. All looks have to agree, because one of the pictures may be a moment
    /// ahead when a game goes from black to a picture.
    pub fn looked(&mut self, only_ours_is_empty: bool) {
        if let Some(t) = &mut self.trial {
            t.looks += 1;
            t.empty += only_ours_is_empty as u32;
        }
    }

    /// It cannot look at the game, so the next question goes to somebody else for a while.
    /// `for_now` means that this one may be asked again.
    pub fn no_judge(&mut self, for_now: bool, now: i64) {
        self.no_judges.retain(|n| now < n.1);
        if !for_now {
            self.no_judges.extend(self.judge().map(|r| (r, now + 30 * SECOND)));
        }
        self.believe(now);
    }

    /// The doubt was unfounded. Menus stand still for long, so the next one may wait a little. It
    /// must not wait too long either: then a blind route would freeze the clip for that time.
    fn believe(&mut self, now: i64) {
        // Windows 10 shows its yellow border while the whole screen is captured.
        let shows = self.trial.take().is_some_and(|t| t.judge == Route::Screen);
        self.trust_until = now + self.trust;
        self.trust = (self.trust * 2).min(if shows { 60 * SECOND } else { 5 * SECOND });
    }

    /// Why routes are out of use, for the check report.
    pub fn notes(&self, now: i64) -> Vec<String> {
        self.refusals.iter().filter(|r| now < r.until).map(|r| format!("{}: {}", r.route.name(), r.why)).collect()
    }
}

impl Run {
    fn doubt(&mut self, now: i64) -> Option<Doubt> {
        let (since, before) = self.counted;
        let mut few = false;
        if now - since >= SECOND {
            few = self.moved - before < MOVING;
            self.counted = (now, self.moved);
        }
        if self.full == Some(false) {
            Some(Doubt::Empty)
        } else {
            few.then_some(Doubt::Still)
        }
    }
}

impl Trial {
    /// Whether the route in use shows the game, or why not. `None` means that it is too early.
    fn verdict(&self, run: &Run, now: i64) -> Option<std::result::Result<(), &'static str>> {
        let Some((first, before)) = self.first else {
            // The judge does not see anything either.
            return (now - self.since >= 2 * TRIAL).then_some(Ok(()));
        };
        let shown = run.moved - before;
        if self.doubt == Doubt::Still && shown >= MOVING {
            return Some(Ok(()));
        }
        if now - first < TRIAL + LATER {
            return None;
        }
        Some(if run.first.is_none() {
            Err("showed nothing at all")
        } else if self.moved >= MOVING && shown * 4 <= self.moved {
            Err("stood still while the game moved")
        } else if self.empty == LOOKS && run.full == Some(false) {
            Err("stayed empty while the game was visible")
        } else {
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Route::*;

    /// What a route sees at some moment.
    #[derive(Clone, Copy, PartialEq)]
    enum Shows {
        Motion,
        Still,
        /// One colour that stands still, and one that is drawn again and again.
        Black,
        BlackMotion,
    }

    impl Shows {
        fn moves(self) -> bool {
            matches!(self, Shows::Motion | Shows::BlackMotion)
        }

        fn empty(self) -> bool {
            matches!(self, Shows::Black | Shows::BlackMotion)
        }
    }

    const TICK: i64 = SECOND / 60;

    fn game() -> Chooser {
        let mut c = Chooser::default();
        c.aim(Scene { window: Some(7), ..Default::default() }, 0);
        c
    }

    #[derive(Default)]
    struct Played {
        /// Which route was opened when, in tenths of a second.
        opened: Vec<(i64, Route)>,
        /// When a second route was asked, and which.
        asked: Vec<(i64, Route)>,
    }

    /// Plays the part of the engine, 60 times per second.
    fn play(c: &mut Chooser, secs: std::ops::Range<i64>, steady: impl Fn(i64) -> bool, shows: impl Fn(Route, i64) -> Shows) -> Played {
        let mut played = Played::default();
        let (mut open, mut key, mut judge) = (c.run.as_ref().map(|r| r.route), 0, None);
        for t in (secs.start * SECOND..secs.end * SECOND).step_by(TICK as usize) {
            if c.check(steady(t), t) {
                open = None;
            }
            if open.is_none() {
                open = c.next(t);
                if let Some(r) = open {
                    c.opened(r, t);
                    played.opened.push((t * 10 / SECOND, r));
                }
            }
            let Some(route) = open else { continue };
            let ours = shows(route, t);
            let first = c.run.as_ref().unwrap().first.is_none();
            if (first || ours.moves()) && c.picture(true, t) || t - key >= SECOND {
                key = t;
                c.keyframe(t, if ours.empty() { 900 } else { 90_000 }, (1920, 1080));
            }
            // The second route needs a tenth of a second to open. Its first picture always comes.
            if c.judge() != judge.map(|j: (Route, i64)| j.0) {
                judge = c.judge().map(|j| (j, t));
                played.asked.extend(judge.map(|j| (t * 10 / SECOND, j.0)));
            }
            let Some((second, since)) = judge.filter(|j| t - j.1 >= SECOND / 10) else { continue };
            let theirs = shows(second, t);
            if theirs.moves() || t - since < SECOND / 10 + TICK {
                c.saw(true, t);
            }
            if c.look_closer(t) {
                c.looked(ours.empty() && !theirs.empty());
            }
        }
        played
    }

    fn always(_: i64) -> bool {
        true
    }

    #[test]
    fn takes_the_best_route_the_computer_allows() {
        assert_eq!(game().next(0), Some(Mirror));
        assert_eq!(Chooser::default().next(0), Some(Duplication), "without a game there is nothing to mirror");
        let mut c = Chooser::default();
        c.allow(vec![Mirror, Screen]);
        assert_eq!(c.next(0), Some(Screen));
    }

    #[test]
    fn a_moving_game_is_left_alone() {
        let p = play(&mut game(), 0..60, always, |_, _| Shows::Motion);
        assert_eq!((p.opened, p.asked), (vec![(0, Mirror)], vec![]));
    }

    #[test]
    fn gives_up_a_mirror_that_sees_nothing() {
        for (blind, why) in [(Shows::Still, "stood still"), (Shows::Black, "stood still"), (Shows::BlackMotion, "stayed empty")] {
            let mut c = game();
            let shows = |r, _| if r == Mirror { blind } else { Shows::Motion };
            let opened = play(&mut c, 0..60, always, shows).opened;
            assert!(matches!(opened[..], [(0, Mirror), (..=25, Duplication)]), "decided soon, and for good: {opened:?}");
            let notes = c.notes(60 * SECOND);
            assert!(notes.len() == 1 && notes[0].contains(why), "{notes:?}");
            // In a window the same game may well be visible.
            let full_screen = c.scene.clone();
            assert!(c.aim(Scene { window: Some(7), size: Some((1280, 720)), exclusive: false }, 60 * SECOND));
            assert_eq!(c.next(60 * SECOND), Some(Mirror));
            // Coming back does not start the guessing again.
            assert!(c.aim(full_screen, 61 * SECOND));
            assert_eq!(play(&mut c, 61..90, always, shows).opened, [(610, Duplication)]);
            assert_eq!(c.notes(90 * SECOND).len(), 1);
        }
        // A slow game takes a little longer.
        let slow = |r, t: i64| if r == Duplication && t / TICK % 6 == 0 { Shows::Motion } else { Shows::Still };
        let opened = play(&mut game(), 0..60, always, slow).opened;
        assert!(matches!(opened[..], [(0, Mirror), (..=25, Duplication)]), "{opened:?}");
    }

    #[test]
    fn a_menu_or_a_loading_screen_is_no_reason_to_give_up() {
        for quiet in [Shows::Still, Shows::Black, Shows::BlackMotion] {
            let mut c = game();
            let p = play(&mut c, 0..600, always, |_, _| quiet);
            assert_eq!((p.opened, c.notes(600 * SECOND)), (vec![(0, Mirror)], vec![]));
            assert!(p.asked.len() <= 105, "asked {} times in ten minutes", p.asked.len());
            // Right after the menu there may still be one more question.
            let p = play(&mut c, 600..660, always, |_, _| Shows::Motion);
            assert!(p.opened.is_empty() && p.asked.len() <= 1);
        }
    }

    /// The hard cases: the picture moves only now and then, and the mirror shows it a little later.
    #[test]
    fn a_picture_that_moves_in_bursts_keeps_its_mirror() {
        let mut n = 88_172_645_463_325_252u64;
        let mut chance = |from: i64, to: i64| {
            n ^= n << 13;
            n ^= n >> 7;
            n ^= n << 17;
            from + (n % (to - from).max(1) as u64) as i64
        };
        let ms = SECOND / 1000;
        for (still, moving) in [((1000, 2000), (200, 300)), ((2000, 6000), (200, 400)), ((3000, 10_000), (250, 600)), ((5000, 20_000), (300, 1000)), ((100, 900), (50, 200))] {
            for quiet in [Shows::Still, Shows::Black] {
                for lag in 0..8 {
                    let (mut turns, mut t) = (Vec::new(), 0);
                    while t < 300 * SECOND {
                        t += chance(still.0, still.1) * ms;
                        let begin = t;
                        t += chance(moving.0, moving.1) * ms;
                        turns.push(begin..t);
                    }
                    let mut c = game();
                    let p = play(&mut c, 0..300, always, |r, t| {
                        let t = if r == Mirror { t - lag * TICK } else { t };
                        let at = turns.partition_point(|b| b.end <= t);
                        if turns.get(at).is_some_and(|b| b.contains(&t)) { Shows::Motion } else { quiet }
                    });
                    assert_eq!((p.opened, c.notes(300 * SECOND)), (vec![(0, Mirror)], vec![]), "still for {still:?}, moving for {moving:?} ms");
                }
            }
        }
    }

    /// The game goes on at any moment, also while a second route is looking.
    #[test]
    fn a_game_that_goes_on_just_then_keeps_its_mirror() {
        for quiet in [Shows::Still, Shows::Black] {
            for at in (0..12_000).step_by(37) {
                let mut c = game();
                let p = play(&mut c, 0..20, always, |r, t| {
                    let lag = if r == Mirror { 2 * TICK } else { 0 };
                    if t - lag > SECOND + at * SECOND / 1000 { Shows::Motion } else { quiet }
                });
                assert_eq!((p.opened, c.notes(20 * SECOND)), (vec![(0, Mirror)], vec![]), "went on after {at} ms");
            }
        }
    }

    #[test]
    fn asks_nobody_while_something_else_would_be_seen() {
        // Behind another window, the whole time.
        let blind = |r, _| if r == Mirror { Shows::Still } else { Shows::Motion };
        let p = play(&mut game(), 0..60, |_| false, blind);
        assert_eq!((p.opened, p.asked), (vec![(0, Mirror)], vec![]));
        // Another window comes to the front, or the game is dragged away, while the second route looks.
        let mut c = game();
        assert_eq!(play(&mut c, 0..60, |t| t < 17 * SECOND / 10, blind).opened, [(0, Mirror)]);
        assert_eq!((c.judge(), c.notes(60 * SECOND)), (None, vec![]));
    }

    #[test]
    fn finds_somebody_else_to_ask() {
        let blind = |r, _| if r == Mirror { Shows::Still } else { Shows::Motion };
        // Turned screens and some laptops do not allow duplication.
        let mut c = game();
        c.allow(vec![Mirror, Screen]);
        let opened = play(&mut c, 0..60, always, blind).opened;
        assert!(matches!(opened[..], [(0, Mirror), (..=25, Screen)]), "{opened:?}");
        // It draws a border on Windows 10, so in a long menu it is asked less and less often.
        let mut c = game();
        c.allow(vec![Mirror, Screen]);
        assert!(play(&mut c, 0..600, always, |_, _| Shows::Still).asked.len() < 16);
        // Next to a game in a window, anything may move on the screen.
        let mut c = game();
        c.allow(vec![Mirror, Screen]);
        c.aim(Scene { window: Some(7), size: Some((1280, 720)), exclusive: false }, 0);
        assert!(play(&mut c, 0..60, always, blind).asked.is_empty());
        // Duplication should be possible, but does not open.
        let mut c = game();
        c.opened(Mirror, 0);
        assert!(!c.check(true, SECOND));
        assert_eq!(c.judge(), Some(Duplication));
        c.no_judge(false, SECOND);
        assert_eq!(c.judge(), None);
        assert!(!c.check(true, 3 * SECOND));
        assert_eq!(c.judge(), Some(Screen));
        // Perhaps only the mode of the screen was changing, so it gets another chance.
        c.no_judge(true, 4 * SECOND);
        assert!(!c.check(true, 40 * SECOND));
        assert_eq!(c.judge(), Some(Duplication));
    }

    #[test]
    fn a_route_that_does_not_open_is_tried_again_later() {
        let mut c = game();
        c.failed(Mirror, &Error::new("refused"), false, 0);
        assert_eq!(c.next(0), Some(Duplication), "the next one takes over at once");
        c.opened(Duplication, 0);
        assert!(!c.check(true, 9 * SECOND));
        assert!(c.check(true, 10 * SECOND));
        c.failed(Mirror, &Error::new("refused"), false, 10 * SECOND);
        c.opened(Duplication, 10 * SECOND);
        assert!(!c.check(true, 49 * SECOND), "less and less often");
        assert!(c.check(true, 50 * SECOND));
        assert_eq!(c.notes(10 * SECOND), ["mirrored game: refused"]);
        assert_eq!(c.notes(50 * SECOND), [""; 0], "that is over");
    }

    #[test]
    fn waits_when_nothing_opens() {
        let mut c = game();
        for r in Route::ALL {
            assert_eq!(c.next(0), Some(r));
            c.failed(r, &Error::new("the driver is restarting"), false, 0);
        }
        assert_eq!(c.next(0), None);
        assert_eq!(c.next(SECOND / 4), Some(Mirror), "starts from the top soon after");
        // An admin prompt forbids duplication for a moment. That is no reason to change to a route
        // that draws a border around the screen.
        let mut c = Chooser::default();
        c.failed(Duplication, &Error::new("denied"), true, 0);
        assert_eq!((c.next(0), c.next(SECOND / 4)), (None, Some(Duplication)));
    }

    #[test]
    fn a_source_that_keeps_breaking_is_replaced() {
        let mut c = Chooser::default();
        for n in 0..3 {
            let t = n * SECOND;
            assert_eq!(c.next(t), Some(Duplication));
            c.opened(Duplication, t);
            c.lost(&Error::new("access lost"), t);
        }
        assert_eq!(c.next(3 * SECOND), Some(Screen));
        // Losing one that worked is normal when a game changes the screen mode.
        let mut c = Chooser::default();
        for n in 0..9 {
            c.opened(Duplication, n * SECOND);
            c.picture(true, n * SECOND);
            c.lost(&Error::new("access lost"), n * SECOND);
        }
        assert_eq!(c.next(9 * SECOND), Some(Duplication));
    }
}
