//! The animation of the logo (MIKSPEC-0106.R8): `animation.yaml` of the
//! folder `splash/`, which names the frames, how fast they play, where the
//! loop starts, which frame is the hold frame and the intervals of the steps
//! of the bar.

/// The most frames an animation may have.
const MAX_FRAMES: usize = 240;

/// What `animation.yaml` says.
#[derive(Debug, PartialEq, Eq)]
pub struct Animation {
    /// The colour of the screen.
    pub background: [u8; 3],
    /// Frames for each second.
    pub frame_rate: u32,
    /// The file names of the frames, in order.
    pub frames: Vec<String>,
    /// The index from which the animation goes on after its last frame.
    pub loop_from: usize,
    /// The index of the frame that the animation ends on.
    pub hold: usize,
    /// The intervals of the steps of the bar, in milliseconds.
    pub step_intervals_ms: Vec<u32>,
}

/// A colour written `#rrggbb`.
fn colour(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}

/// The animation of `text`, or why it is not valid.
pub fn parse(text: &[u8]) -> Result<Animation, String> {
    let at =
        |line: usize, column: usize, what: &str| format!("line {line}, column {column}: {what}");
    let root =
        mikros_yaml::parse(text).map_err(|e| at(e.line, e.column, &format!("{:?}", e.kind)))?;
    let map = root.map().map_err(|e| at(e.line, e.column, "not a map"))?;

    let known = [
        "background",
        "frame_rate",
        "frames",
        "loop_from",
        "hold",
        "step_intervals_ms",
    ];
    if let Some(entry) = map.unknown(&known).next() {
        return Err(at(entry.line, entry.column, "an unknown key"));
    }
    let key = |name: &str| {
        map.get(name)
            .ok_or_else(|| format!("the key {name} is missing"))
    };
    let wrong = |node: &mikros_yaml::Node, what: &str| at(node.line, node.column, what);

    let node = key("background")?;
    let background = node
        .string()
        .ok()
        .and_then(colour)
        .ok_or_else(|| wrong(node, "background is not a colour written \"#rrggbb\""))?;

    let node = key("frame_rate")?;
    let frame_rate =
        node.integer(1, 60)
            .map_err(|_| wrong(node, "frame_rate is not an integer from 1 to 60"))? as u32;

    let node = key("frames")?;
    let list = node
        .list()
        .map_err(|_| wrong(node, "frames is not a list"))?;
    if list.is_empty() || list.len() > MAX_FRAMES {
        return Err(wrong(node, "frames does not hold 1 to 240 names"));
    }
    let frames = list
        .iter()
        .map(|f| {
            f.string()
                .map(str::to_owned)
                .map_err(|_| wrong(f, "a frame is not a file name"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(name) = frames.iter().find(|n| n.is_empty() || n.contains('/')) {
        return Err(wrong(
            node,
            &format!("the frame {name:?} is not a file name"),
        ));
    }

    let node = key("loop_from")?;
    let loop_from =
        node.integer(0, frames.len() as i64 - 1)
            .map_err(|_| wrong(node, "loop_from is not an index of the frames"))? as usize;

    let node = key("hold")?;
    let hold = node
        .integer(loop_from as i64, frames.len() as i64 - 1)
        .map_err(|_| wrong(node, "hold is not an index of the frames from loop_from on"))?
        as usize;

    let node = key("step_intervals_ms")?;
    let list = node
        .list()
        .map_err(|_| wrong(node, "step_intervals_ms is not a list"))?;
    if list.is_empty() || list.len() > 64 {
        return Err(wrong(
            node,
            "step_intervals_ms does not hold 1 to 64 integers",
        ));
    }
    let step_intervals_ms = list
        .iter()
        .map(|i| {
            i.integer(80, 400)
                .map(|v| v as u32)
                .map_err(|_| wrong(i, "an interval is not from 80 to 400"))
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Animation {
        background,
        frame_rate,
        frames,
        loop_from,
        hold,
        step_intervals_ms,
    })
}

impl Animation {
    /// The index of the frame that shows `elapsed_ms` after the first one
    /// did, and whether it is the hold frame that stays: the frames play in
    /// order at the frame rate, and go on from `loop_from` after the last
    /// one; once `released` says when `Release` was called, they play on to
    /// the hold frame and stay on it.
    pub fn frame_at(&self, elapsed_ms: u64, released: Option<u64>) -> (usize, bool) {
        let count = self.frames.len() as u64;
        let ticks = elapsed_ms * u64::from(self.frame_rate) / 1000;
        let looped = |tick: u64| {
            if tick < count {
                return tick;
            }
            let period = count - self.loop_from as u64;
            self.loop_from as u64 + (tick - count) % period
        };

        let Some(released) = released.filter(|&r| r <= elapsed_ms) else {
            return (looped(ticks) as usize, false);
        };
        // The tick at which `Release` came, and the first time after it that
        // the loop reaches the hold frame.
        let from = released * u64::from(self.frame_rate) / 1000;
        let mut tick = from;
        while looped(tick) as usize != self.hold {
            tick += 1;
        }
        if ticks >= tick {
            (self.hold, true)
        } else {
            (looped(ticks) as usize, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "background: \"#101018\"\nframe_rate: 10\nframes: [a.bmp, b.bmp, c.bmp, d.bmp]\nloop_from: 1\nhold: 3\nstep_intervals_ms: [100, 250]\n";

    fn animation() -> Animation {
        parse(GOOD.as_bytes()).unwrap()
    }

    #[test]
    fn reads_the_keys() {
        let a = animation();
        assert_eq!(a.background, [0x10, 0x10, 0x18]);
        assert_eq!((a.frame_rate, a.loop_from, a.hold), (10, 1, 3));
        assert_eq!(a.frames, ["a.bmp", "b.bmp", "c.bmp", "d.bmp"]);
        assert_eq!(a.step_intervals_ms, [100, 250]);
    }

    #[test]
    fn refuses_what_the_table_does_not_allow() {
        let bad = |from: &str, to: &str| parse(GOOD.replace(from, to).as_bytes()).is_err();
        assert!(bad("\"#101018\"", "\"#10101\""));
        assert!(bad("\"#101018\"", "red"));
        assert!(bad("frame_rate: 10", "frame_rate: 0"));
        assert!(bad("frame_rate: 10", "frame_rate: 61"));
        assert!(bad("loop_from: 1", "loop_from: 4"));
        // The hold frame is at least the loop's first.
        assert!(bad("hold: 3", "hold: 0"));
        assert!(bad("hold: 3", "hold: 4"));
        assert!(bad("[100, 250]", "[79]"));
        assert!(bad("[100, 250]", "[401]"));
        assert!(bad("[100, 250]", "[]"));
        assert!(bad("a.bmp", "dir/a.bmp"));
        assert!(bad("frame_rate: 10\n", "frame_rate: 10\nextra: 1\n"));
        assert!(parse(b"frame_rate: 10\n").is_err());
        assert!(parse(b"- a\n").is_err());
    }

    #[test]
    fn limits_the_frames_and_the_intervals() {
        let many: Vec<String> = (0..241).map(|i| format!("f{i}.bmp")).collect();
        let text = format!(
            "background: \"#000000\"\nframe_rate: 1\nframes: [{}]\nloop_from: 0\nhold: 0\nstep_intervals_ms: [100]\n",
            many.join(", ")
        );
        assert!(parse(text.as_bytes()).is_err());
        let ok = text.replace(", f240.bmp", "");
        assert!(parse(ok.as_bytes()).is_ok());
        let intervals: Vec<String> = (0..65).map(|_| "100".to_owned()).collect();
        let text = GOOD.replace("[100, 250]", &format!("[{}]", intervals.join(", ")));
        assert!(parse(text.as_bytes()).is_err());
    }

    #[test]
    fn plays_the_frames_in_order_and_goes_on_from_loop_from() {
        let a = animation();
        // 10 frames a second: a frame every 100 ms.
        let at = |ms| a.frame_at(ms, None);
        assert_eq!(at(0), (0, false));
        assert_eq!(at(99), (0, false));
        assert_eq!(at(100), (1, false));
        assert_eq!(at(399), (3, false));
        // After the last frame it goes on from frame 1: 1, 2, 3, 1, 2, 3.
        assert_eq!(
            [at(400).0, at(500).0, at(600).0, at(700).0, at(800).0],
            [1, 2, 3, 1, 2]
        );
    }

    #[test]
    fn plays_on_to_the_hold_frame_after_release_and_stays() {
        let a = animation();
        // Released at 450 ms, at tick 4, which shows frame 1 again: the loop
        // reaches the hold frame 3 at tick 6, 600 ms.
        assert_eq!(a.frame_at(450, Some(450)), (1, false));
        assert_eq!(a.frame_at(599, Some(450)), (2, false));
        assert_eq!(a.frame_at(600, Some(450)), (3, true));
        assert_eq!(a.frame_at(5000, Some(450)), (3, true));
        // A release that has not come yet changes nothing.
        assert_eq!(a.frame_at(100, Some(450)), (1, false));
    }
}
