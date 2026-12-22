//! One outstanding movement at a time. Only verified S1 advances change the output.
use super::*;
use windows::Win32::{
    System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    UI::Accessibility::*,
};

const UNSTABLE: &str = "Content did not settle. Exclude animations or try Manual scroll.";
const NO_TARGET: &str =
    "No verified scroll movement. Select the document area or try Manual scroll.";
const LOST: &str = "Scrolling target changed. Refocus the document and retry.";
const OVERLAP: &str = "Could not verify overlap. Select a taller region or use Manual scroll.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Pattern,
    Wheel,
    Down,
}
trait Driver {
    fn advance(&mut self, method: Method, units: u32) -> Result<(), String>;
    fn position(&self) -> Option<f64> {
        None
    }
    fn can_down(&self) -> bool {
        false
    }
}

fn adapt(height: u32, units: u32, delta: u32) -> u32 {
    // Target about a quarter viewport. Grow slowly, back off immediately.
    ((height as u64 * units as u64) / (4 * delta.max(1) as u64)).clamp(1, (units + 1).min(6) as u64)
        as u32
}
fn quiet(a: &CapturedImage, b: &CapturedImage) -> bool {
    if a.width != b.width || a.height != b.height {
        return false;
    }
    let budget = a.bgra.len() / 4000;
    a.bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.bgra.as_chunks::<4>().0.iter())
        .filter(|(x, y)| x != y)
        .take(budget + 1)
        .count()
        <= budget
}

fn settle(
    s: &Signals,
    grab: &mut impl FnMut() -> Result<CapturedImage, String>,
    wait: &mut impl FnMut(u64),
) -> Result<CapturedImage, String> {
    let start = std::time::Instant::now();
    let mut last = None;
    let mut stable = 0;
    for i in 0..24 {
        s.check()?;
        wait(if i == 0 { 75 } else { 45 });
        s.check()?;
        let grab_start = std::time::Instant::now();
        let img = grab()?;
        if last.as_ref().is_some_and(|prev| quiet(prev, &img)) {
            stable += 1;
        } else {
            stable = 0
        }
        logger::scroll_trace(|| {
            format!(
                "sample={i} elapsed_ms={} read_and_compare_us={} stable_streak={stable}",
                start.elapsed().as_millis(),
                grab_start.elapsed().as_micros()
            )
        });
        if stable >= 2 {
            return Ok(img);
        }
        if i == 10 {
            s.status("Settling • retrying…".into(), true);
        }
        last = Some(img);
    }
    Err(UNSTABLE.into())
}

fn run(
    driver: &mut impl Driver,
    mut method: Method,
    s: &Signals,
    mut grab: impl FnMut() -> Result<CapturedImage, String>,
    mut wait: impl FnMut(u64),
) -> Result<CapturedImage, String> {
    let first = settle(s, &mut grab, &mut wait)?;
    let height = first.height;
    let mut engine = Stitcher::new(frame(first), super::LIMITS, &s.cancel)
        .map_err(|e| format!("Scroll region: {e:?}"))?;
    let mut steps = 0;
    let mut units = 1;
    let mut still = 0;
    'steps: for _ in 0..1024 {
        s.check()?;
        let before = if method == Method::Pattern {
            driver.position()
        } else {
            None
        };
        if s.finish.load(Ordering::Acquire) || before.is_some_and(|p| p >= 100.0) {
            s.check()?;
            if engine.awaiting_confirmation() {
                return Err(OVERLAP.into());
            }
            logger::log_info(
                "scroll",
                &format!(
                    "automatic method={method:?} steps={steps} height={}",
                    engine.image().height
                ),
            );
            let img = engine.finish();
            return Ok(CapturedImage {
                width: img.width,
                height: img.height,
                bgra: img.bgra,
            });
        }
        s.status(
            format!("{} px • {steps} steps • {method:?}", engine.image().height),
            false,
        );
        s.check()?;
        let issued = std::time::Instant::now();
        driver.advance(method, units)?;
        logger::scroll_trace(|| {
            format!("accepted_steps={steps} method={method:?} units={units} prior_percent={before:?} dispatch_us={}",issued.elapsed().as_micros())
        });
        let mut attempts = 0;
        let step = loop {
            let next = settle(s, &mut grab, &mut wait)?;
            let mut movement = engine.push(frame(next), &s.cancel);
            logger::scroll_trace(|| {
                format!(
                    "retry={attempts} since_command_ms={} result={movement:?} {}",
                    issued.elapsed().as_millis(),
                    format_diag(&engine.last_diagnostics())
                )
            });
            if movement == Err(Error::Uncertain)
                && engine.last_diagnostics().reason == RejectReason::ConfirmEdges
            {
                // Exactly one minimum step may corroborate a provisional seam.
                // Neither step is published until both validate.
                units = 1;
                s.status("Checking fixed edges…".into(), false);
                continue 'steps;
            }
            if movement == Err(Error::Uncertain)
                && engine.last_diagnostics().reason == RejectReason::RenderingChange
            {
                movement = Ok(Step::Duplicate);
            }
            match movement {
                Ok(step @ Step::Scrolled(_)) => break step,
                Ok(Step::Duplicate) => {
                    // A UIA provider can report the new position before the pixels
                    // arrive. Do not send more input until that movement is verified.
                    if !matches!((before,driver.position()),(Some(a),Some(b)) if (b-a).abs()>0.00001)
                    {
                        break Step::Duplicate;
                    }
                    if attempts >= 2 {
                        return Err(OVERLAP.into());
                    }
                    attempts += 1;
                    s.status(format!("Waiting for redraw {attempts}/2"), true);
                }
                Err(Error::Uncertain | Error::Reverse) if attempts < 2 => {
                    attempts += 1;
                    s.status(format!("Checking overlap • {attempts}/2"), true);
                }
                Err(Error::Uncertain | Error::Reverse) => return Err(OVERLAP.into()),
                Err(e) => return Err(format!("Capture stopped ({e:?}). Try a shorter region.")),
            }
        };
        match step {
            Step::Scrolled(delta) => {
                still = 0;
                steps += 1;
                units = adapt(height, units, delta);
            }
            Step::Duplicate => {
                let after = driver.position();
                logger::scroll_trace(|| format!("stationary after_percent={after:?}"));
                if before.is_some() && before != after {
                    return Err(OVERLAP.into());
                }
                still += 1;
                units = 1;
                s.status(
                    format!("{} px • Checking end {still}/3", engine.image().height),
                    false,
                );
                if still >= 3 {
                    if steps > 0 && after.is_none_or(|p| p >= 100.0) {
                        s.finish.store(true, Ordering::Release);
                    } else if steps == 0 {
                        method = match method {
                            Method::Pattern => Method::Wheel,
                            Method::Wheel if driver.can_down() => Method::Down,
                            _ => return Err(NO_TARGET.into()),
                        };
                        still = 0;
                    } else {
                        return Err(NO_TARGET.into());
                    }
                }
            }
        }
    }
    Err("Scroll step limit reached. Capture shorter sections.".into())
}

fn center(rect: Rect) -> POINT {
    POINT {
        x: rect.left + rect.width() / 2,
        y: rect.top + rect.height() / 2,
    }
}
fn eligible(region: Rect, pane: Rect) -> bool {
    let p = center(region);
    pane.contains(p.x, p.y)
        && pane
            .intersection(region)
            .is_some_and(|r| r.width() >= 32 && r.height() >= 64)
}

struct Native<'a> {
    target: HWND,
    child: HWND,
    wheel_safe: bool,
    rect: Rect,
    signals: &'a Signals,
    automation: Option<IUIAutomation2>,
    pattern: Option<IUIAutomationScrollPattern>,
}
impl Native<'_> {
    fn verify(&self) -> Result<(), String> {
        self.signals.check()?;
        unsafe {
            if GetForegroundWindow() != self.target
                || GetAncestor(self.child, GA_ROOT) != self.target
                || WindowFromPoint(center(self.rect)) != self.child
            {
                return Err(LOST.into());
            }
        }
        Ok(())
    }
    unsafe fn discover(&mut self) -> windows::core::Result<()> {
        let u: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        u.SetConnectionTimeout(400)?;
        u.SetTransactionTimeout(400)?;
        self.automation = Some(u.clone());
        let walker = u.RawViewWalker()?;
        let mut element = u.ElementFromPoint(center(self.rect))?;
        let started = std::time::Instant::now();
        for _ in 0..12 {
            if self.verify().is_err()
                || started.elapsed() > Duration::from_secs(2)
                || self.signals.finish.load(Ordering::Acquire)
            {
                break;
            }
            if element.CurrentControlType().is_ok_and(|kind| {
                [
                    UIA_SpinnerControlTypeId,
                    UIA_SliderControlTypeId,
                    UIA_ComboBoxControlTypeId,
                ]
                .contains(&kind)
            }) {
                self.wheel_safe = false;
            }
            if let Ok(p) =
                element.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
            {
                let r = element.CurrentBoundingRectangle()?;
                if eligible(self.rect, Rect::new(r.left, r.top, r.right, r.bottom))
                    && p.CurrentVerticallyScrollable()?.as_bool()
                {
                    self.pattern = Some(p);
                    break;
                }
            }
            if element.CurrentNativeWindowHandle().ok() == Some(self.target) {
                break;
            }
            element = walker.GetParentElement(&element)?;
        }
        Ok(())
    }

    // Only an already focused read-only document may receive Down. Never focus
    // a different control, edit text, or change a list selection to enable it.
    unsafe fn document(&self) -> Option<HWND> {
        let u = self.automation.as_ref()?;
        let e = u.GetFocusedElement().ok()?;
        if e.CurrentControlType().ok()? != UIA_DocumentControlTypeId {
            return None;
        }
        let value = e
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .ok()?;
        if !value.CurrentIsReadOnly().ok()?.as_bool() {
            return None;
        }
        let r = e.CurrentBoundingRectangle().ok()?;
        if !eligible(self.rect, Rect::new(r.left, r.top, r.right, r.bottom)) {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(GetWindowThreadProcessId(self.target, None), &mut info).ok()?;
        (info.hwndFocus == self.child && e.CurrentNativeWindowHandle().ok()? == self.child)
            .then_some(self.child)
    }
    unsafe fn send(&self, msg: u32, w: usize, l: isize) -> Result<(), String> {
        self.verify()?;
        if msg != WM_KEYUP && super::input::modified() {
            return Err("Release modifier keys and retry scrolling.".into());
        }
        if SendMessageTimeoutW(
            self.child,
            msg,
            WPARAM(w),
            LPARAM(l),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            300,
            None,
        )
        .0 == 0
        {
            return Err("Target not responding. Try Manual scroll.".into());
        }
        Ok(())
    }
}
impl Driver for Native<'_> {
    fn position(&self) -> Option<f64> {
        unsafe {
            self.pattern
                .as_ref()?
                .CurrentVerticalScrollPercent()
                .ok()
                .filter(|p| (0.0..=100.0).contains(p))
        }
    }
    fn can_down(&self) -> bool {
        unsafe { self.document().is_some() }
    }
    fn advance(&mut self, method: Method, units: u32) -> Result<(), String> {
        unsafe {
            self.verify()?;
            if method != Method::Pattern {
                self.pattern = None
            }
            let p = center(self.rect);
            for _ in 0..units {
                self.verify()?;
                if self.signals.finish.load(Ordering::Acquire) {
                    break;
                }
                match method {
                    Method::Pattern => {
                        if self.position().is_some_and(|v| v >= 100.) {
                            break;
                        }
                        self.verify()?;
                        if self
                            .pattern
                            .as_ref()
                            .ok_or(NO_TARGET)?
                            .Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement)
                            .is_err()
                        {
                            // Validate any motion before allowing fallback. A provider may fail after moving.
                            break;
                        }
                    }
                    Method::Wheel => {
                        if !self.wheel_safe {
                            return Err(NO_TARGET.into());
                        }
                        let xy = (p.x as u16 as u32) | ((p.y as u16 as u32) << 16);
                        self.send(WM_MOUSEWHEEL, (-120i16 as u16 as usize) << 16, xy as isize)?;
                    }
                    Method::Down => {
                        self.document().ok_or(NO_TARGET)?;
                        self.send(WM_KEYDOWN, 0x28, 0x01500001)?;
                        self.send(WM_KEYUP, 0x28, 0xc1500001u32 as i32 as isize)?;
                    }
                }
            }
        }
        Ok(())
    }
}
pub(super) fn capture(
    target: isize,
    rect: Rect,
    s: &Signals,
    mut grab: impl FnMut() -> Result<CapturedImage, String>,
    wait: impl FnMut(u64),
) -> Result<CapturedImage, String> {
    let target = HWND(target as *mut _);
    let child = unsafe { WindowFromPoint(center(rect)) };
    let mut driver = Native {
        target,
        child,
        wheel_safe: true,
        rect,
        signals: s,
        automation: None,
        pattern: None,
    };
    driver.verify()?;
    s.status("Finding scroll area…".into(), false);
    unsafe {
        let _ = driver.discover();
    }
    let method = if driver.pattern.is_some() {
        Method::Pattern
    } else {
        Method::Wheel
    };
    logger::log_info("scroll", &format!("automatic start method={method:?}"));
    run(
        &mut driver,
        method,
        s,
        || {
            s.check()?;
            if unsafe { GetForegroundWindow() != target || WindowFromPoint(center(rect)) != child }
            {
                return Err(LOST.into());
            }
            grab()
        },
        wait,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::scroll::tests::rows;
    use std::cell::Cell;

    struct Fake<'a> {
        offset: &'a Cell<u32>,
        respond: Method,
        end: u32,
        moves: Vec<(Method, u32)>,
        down_allowed: bool,
    }
    impl Driver for Fake<'_> {
        fn advance(&mut self, m: Method, n: u32) -> Result<(), String> {
            self.moves.push((m, n));
            if m == self.respond {
                self.offset.set((self.offset.get() + 16 * n).min(self.end))
            }
            Ok(())
        }
        fn can_down(&self) -> bool {
            self.down_allowed
        }
        fn position(&self) -> Option<f64> {
            (self.respond == Method::Pattern)
                .then(|| self.offset.get() as f64 * 100. / self.end as f64)
        }
    }
    fn fake(offset: &Cell<u32>, respond: Method) -> Fake<'_> {
        Fake {
            offset,
            respond,
            end: 240,
            moves: vec![],
            down_allowed: false,
        }
    }
    #[test]
    fn target_must_cover_the_selected_center_and_have_usable_area() {
        let r = Rect::new(-600, 100, -200, 500);
        assert!(eligible(r, Rect::new(-700, 90, -150, 550)));
        assert!(!eligible(r, Rect::new(-600, 100, -420, 500)));
        assert!(!eligible(r, Rect::new(-405, 290, -395, 310)));
    }
    #[test]
    fn adaptive_pattern_stops_at_bottom_without_extra_input() {
        let y = Cell::new(0);
        let mut d = fake(&y, Method::Pattern);
        let img = run(
            &mut d,
            Method::Pattern,
            &Signals::default(),
            || Ok(rows(y.get(), 256)),
            |_| {},
        )
        .unwrap();
        assert_eq!(img.bgra, rows(0, 496).bgra);
        assert_eq!(
            d.moves.iter().map(|m| m.1).collect::<Vec<_>>(),
            [1, 2, 3, 4, 4, 4]
        );
        assert_eq!(adapt(256, 4, 170), 1);
    }
    #[test]
    fn delayed_redraw_never_advances_again_before_matching() {
        let y = Cell::new(0);
        let mut d = fake(&y, Method::Pattern);
        d.end = 16;
        let mut reads = 0;
        let img = run(
            &mut d,
            Method::Pattern,
            &Signals::default(),
            || {
                reads += 1;
                Ok(rows(if reads <= 6 { 0 } else { y.get() }, 256))
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(d.moves.len(), 1);
        assert_eq!(img.bgra, rows(0, 272).bgra);
    }
    #[test]
    fn wheel_fallback_and_three_stationary_probes() {
        let y = Cell::new(0);
        let mut d = fake(&y, Method::Wheel);
        let img = run(
            &mut d,
            Method::Pattern,
            &Signals::default(),
            || Ok(rows(y.get(), 256)),
            |_| {},
        )
        .unwrap();
        assert_eq!(img.bgra, rows(0, 496).bgra);
        assert_eq!(&d.moves[..3], &[(Method::Pattern, 1); 3]);
        assert_eq!(d.moves.len(), 3 + 6 + 3);
    }
    #[test]
    fn down_requires_validation_and_initial_no_motion_is_not_success() {
        for allowed in [false, true] {
            let y = Cell::new(0);
            let mut d = fake(&y, Method::Down);
            d.down_allowed = allowed;
            let result = run(
                &mut d,
                Method::Wheel,
                &Signals::default(),
                || Ok(rows(y.get(), 256)),
                |_| {},
            );
            assert_eq!(result.is_ok(), allowed);
            assert_eq!(d.moves.iter().any(|m| m.0 == Method::Down), allowed);
        }
    }
    #[test]
    fn animation_times_out_before_sending_commands() {
        let y = Cell::new(0);
        let mut d = fake(&y, Method::Wheel);
        let mut reads = 0;
        let result = run(
            &mut d,
            Method::Wheel,
            &Signals::default(),
            || {
                reads += 1;
                Ok(rows(reads, 256))
            },
            |_| {},
        );
        assert_eq!(result.err().as_deref(), Some(UNSTABLE));
        assert_eq!(reads, 24);
        assert!(d.moves.is_empty());
    }
    #[test]
    fn rejected_overlap_retries_same_position_then_fails_without_publishing() {
        let y = Cell::new(0);
        let mut d = fake(&y, Method::Wheel);
        let result = run(
            &mut d,
            Method::Wheel,
            &Signals::default(),
            || Ok(rows(y.get() * 30, 256)),
            |_| {},
        );
        assert_eq!(result.err().as_deref(), Some(OVERLAP));
        assert_eq!(d.moves.len(), 1);
    }
    #[test]
    fn cancel_and_enter_during_step_do_not_issue_another_command() {
        for cancel in [false, true] {
            let y = Cell::new(0);
            let mut d = fake(&y, Method::Wheel);
            let s = Signals::default();
            let result = run(
                &mut d,
                Method::Wheel,
                &s,
                || Ok(rows(y.get(), 256)),
                |_| {
                    if y.get() > 0 {
                        if cancel {
                            s.cancel.store(true, Ordering::Release)
                        } else {
                            s.finish.store(true, Ordering::Release)
                        }
                    }
                },
            );
            assert_eq!(d.moves.len(), 1);
            if cancel {
                assert!(result.is_err())
            } else {
                assert_eq!(result.unwrap().bgra, rows(0, 272).bgra)
            }
        }
    }
}

#[test]
#[ignore = "requires the full tools/s32 rendered corpus"]
fn rendered_controller_replay() {
    use std::cell::Cell;
    struct Replay<'a>(&'a Cell<usize>);
    impl Driver for Replay<'_> {
        fn advance(&mut self, _: Method, units: u32) -> Result<(), String> {
            assert_eq!(units, 1);
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }
    let root = std::path::PathBuf::from(std::env::var_os("EZSNIP_PAIRS").unwrap());
    let pairs = std::fs::read_to_string(root.join("pairs.txt")).unwrap();
    for (id, mode, delta, blocked) in [
        (1, Method::Wheel, 120, false),
        (9, Method::Wheel, 120, true),
        (22, Method::Pattern, 48, false),
        (30, Method::Pattern, 48, true),
    ] {
        let line = pairs
            .lines()
            .find(|l| l.starts_with(&format!("{id} ")))
            .unwrap();
        let mut paths = line.split_whitespace().skip(1);
        let a = CapturedImage::load_png(&root.join(paths.next().unwrap())).unwrap();
        let b = CapturedImage::load_png(&root.join(paths.next().unwrap())).unwrap();
        let commands = Cell::new(0);
        let mut elapsed = 0;
        let s = Signals::default();
        let output = run(
            &mut Replay(&commands),
            mode,
            &s,
            || {
                if commands.get() == 0 {
                    Ok(a.clone())
                } else {
                    s.finish.store(true, Ordering::Release);
                    Ok(b.clone())
                }
            },
            |ms| elapsed += ms,
        );
        println!("pair {id} mode={mode:?} blocked={blocked} scheduled_wait_ms={elapsed}");
        assert_eq!(commands.get(), 1);
        if blocked {
            assert_eq!(output.err().as_deref(), Some(OVERLAP));
            assert_eq!(elapsed, 330);
        } else {
            assert_eq!(output.unwrap().height, a.height + delta);
        }
    }

    for (id, mode) in [(8, Method::Wheel), (34, Method::Pattern)] {
        let load = |i: usize, t: &str| {
            CapturedImage::load_png(&root.join(format!("{i}-{t}.png"))).unwrap()
        };
        let frames = [load(id, "base"), load(id, "165"), load(id + 1, "560")];
        let commands = Cell::new(0);
        let s = Signals::default();
        let image = run(
            &mut Replay(&commands),
            mode,
            &s,
            || {
                if commands.get() == 2 {
                    s.finish.store(true, Ordering::Release);
                }
                Ok(frames[commands.get()].clone())
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(commands.get(), 2);
        assert_eq!(image.height, frames[0].height + 120);
    }
}
