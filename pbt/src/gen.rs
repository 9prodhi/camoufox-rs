//! Valid-by-construction inputs and strict shrinkers for mouse trajectories.

use crate::sigmadrift::{SdConfig, COORD_LIMIT, MIN_TARGET_WIDTH};
use ephyra::{gens, BoxGen, GenExt, Source};
use std::{num::NonZeroU64, ops::ControlFlow};

pub const VIEWPORT: (f64, f64) = (1280.0, 720.0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl TargetRect {
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// Pixel coordinates use half-open bounds on both axes.
    pub fn contains_pixel(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.w).contains(&f64::from(x))
            && (self.y..self.y + self.h).contains(&f64::from(y))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveTask {
    pub start: (f64, f64),
    pub target: TargetRect,
    pub seed: NonZeroU64,
}

impl MoveTask {
    pub fn target_width(&self) -> f64 {
        self.target.w.min(self.target.h)
    }

    pub fn distance(&self) -> f64 {
        let center = self.target.center();
        (self.start.0 - center.0).hypot(self.start.1 - center.1)
    }
}

/// R45 eligibility for the per-move gap-grid property (not the pooled bar).
pub fn gap_move_eligible(t: &MoveTask) -> bool {
    t.distance() >= 200.0
}

/// Use the task's smaller target dimension with the default trajectory settings.
pub fn cfg_for(t: &MoveTask) -> SdConfig {
    SdConfig {
        target_width: t.target_width(),
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Partition {
    SubPixel,
    Tiny,
    Normal,
    Large,
    LongTiny,
}

pub fn partition(t: &MoveTask) -> Partition {
    if t.distance() < 1.0 {
        Partition::SubPixel
    } else if t.target.w == 0.5 && t.target.h == 0.5 {
        Partition::LongTiny
    } else if t.target_width() <= 12.0 {
        Partition::Tiny
    } else if t.target_width() <= 120.0 {
        Partition::Normal
    } else {
        Partition::Large
    }
}

/// The support includes valid shrink results, including resized targets and
/// starts between grid points. Only initial draws must be on the quarter grid.
#[ephyra::generator]
pub fn move_task_valid(t: &MoveTask) -> bool {
    let r = t.target;
    let coordinates = [t.start.0, t.start.1, r.x, r.y, r.x + r.w, r.y + r.h];
    if !r.w.is_finite()
        || !r.h.is_finite()
        || t.target_width() < MIN_TARGET_WIDTH
        || coordinates
            .iter()
            .any(|c| !c.is_finite() || !(-COORD_LIMIT..=COORD_LIMIT).contains(c))
    {
        return false;
    }
    partition(t) == Partition::LongTiny
        || ((0.0..=VIEWPORT.0).contains(&t.start.0)
            && (0.0..=VIEWPORT.1).contains(&t.start.1)
            && r.x >= 0.0
            && r.y >= 0.0
            && r.x + r.w <= VIEWPORT.0
            && r.y + r.h <= VIEWPORT.1)
}

fn quarter(g: &mut Source, lo: f64, hi: f64) -> f64 {
    g.int((lo * 4.0) as i64..=(hi * 4.0) as i64) as f64 / 4.0
}

fn seed(g: &mut Source) -> NonZeroU64 {
    NonZeroU64::new(g.int(1u64..=u64::MAX)).expect("the seed range excludes zero")
}

fn viewport_task(g: &mut Source, lo: f64, hi: f64, subpixel: bool) -> MoveTask {
    let w = quarter(g, lo, hi);
    let h = quarter(g, lo, hi);
    let target = TargetRect {
        x: quarter(g, 0.0, VIEWPORT.0 - w),
        y: quarter(g, 0.0, VIEWPORT.1 - h),
        w,
        h,
    };
    let start = if subpixel {
        let (x, y) = target.center();
        // A quarter-grid target can have an eighth-grid center. Rounding
        // first keeps the start on the quarter grid and the offset <= 0.375.
        (
            ((x * 4.0).round() + g.int(-1i32..=1) as f64) / 4.0,
            ((y * 4.0).round() + g.int(-1i32..=1) as f64) / 4.0,
        )
    } else {
        (quarter(g, 0.0, VIEWPORT.0), quarter(g, 0.0, VIEWPORT.1))
    };
    MoveTask {
        start,
        target,
        seed: seed(g),
    }
}

fn long_tiny_task(g: &mut Source) -> MoveTask {
    let mut t = MoveTask {
        start: (
            quarter(g, -COORD_LIMIT, COORD_LIMIT),
            quarter(g, -COORD_LIMIT, COORD_LIMIT),
        ),
        target: TargetRect {
            x: quarter(g, -COORD_LIMIT, COORD_LIMIT - 0.5),
            y: quarter(g, -COORD_LIMIT, COORD_LIMIT - 0.5),
            w: 0.5,
            h: 0.5,
        },
        seed: seed(g),
    };
    // SubPixel has precedence and requires viewport containment. Construct
    // a distant start in the rare near-center case without rejecting a draw.
    if t.distance() < 1.0 {
        t.start.0 = if t.target.center().0 >= 0.0 {
            -COORD_LIMIT
        } else {
            COORD_LIMIT
        };
    }
    t
}

#[ephyra::generator(move_task_valid)]
pub fn move_task() -> BoxGen<MoveTask> {
    gens::frequency(vec![
        (
            1,
            (|g: &mut Source| viewport_task(g, 13.0, 120.0, true)).boxed(),
        ),
        (
            3,
            (|g: &mut Source| viewport_task(g, 4.0, 12.0, false)).boxed(),
        ),
        (
            5,
            (|g: &mut Source| viewport_task(g, 13.0, 120.0, false)).boxed(),
        ),
        (
            1,
            (|g: &mut Source| viewport_task(g, 121.0, 400.0, false)).boxed(),
        ),
        (1, long_tiny_task.boxed()),
    ])
    .with_shrink(shrink_move_task)
    .boxed()
}

pub fn move_task_size(t: &MoveTask) -> u64 {
    t.distance().ceil() as u64 * 4096
        + ((t.target.w - 20.0).abs().ceil() as u64 + (t.target.h - 20.0).abs().ceil() as u64) * 4
        + u64::from(t.start.0.fract() != 0.0)
        + u64::from(t.start.1.fract() != 0.0)
}

fn shrink_move_task(
    t: &MoveTask,
    visit: &mut dyn FnMut(MoveTask) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let center = t.target.center();
    let distance = t.distance();
    let size = move_task_size(t);
    let mut offer = |candidate: MoveTask| {
        if move_task_valid(&candidate)
            && candidate.distance() <= distance
            && move_task_size(&candidate) < size
        {
            visit(candidate)?;
        }
        ControlFlow::Continue(())
    };
    // Offer per-axis candidates replacing one start coordinate with the integer nearest the target center.
    offer(MoveTask {
        start: (center.0.round(), t.start.1),
        ..*t
    })?;
    offer(MoveTask {
        start: (t.start.0, center.1.round()),
        ..*t
    })?;
    if distance >= 2.0 {
        offer(MoveTask {
            start: ((t.start.0 + center.0) / 2.0, (t.start.1 + center.1) / 2.0),
            ..*t
        })?;
    }
    offer(MoveTask {
        target: TargetRect {
            x: center.0 - 10.0,
            y: center.1 - 10.0,
            w: 20.0,
            h: 20.0,
        },
        ..*t
    })
}

#[ephyra::generator]
pub fn fitts_config_valid(c: &SdConfig) -> bool {
    c.validate().is_ok()
        && (0.0..=200.0).contains(&c.fitts_a)
        && c.fitts_a.fract() == 0.0
        && (50.0..=300.0).contains(&c.fitts_b)
        && c.fitts_b.fract() == 0.0
}

#[ephyra::generator(fitts_config_valid)]
pub fn fitts_config() -> BoxGen<SdConfig> {
    (|g: &mut Source| SdConfig {
        fitts_a: g.int(0..=200) as f64,
        fitts_b: g.int(50..=300) as f64,
        ..SdConfig::default()
    })
    .boxed()
}
