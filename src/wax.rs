//! Reduced-order two-reservoir convection. A parcel owns wax from the moment
//! it draws from a reservoir until it deposits it. The optical field is not
//! the solver: surface tension, drag and heat are represented by a few modes.
use crate::flow::{
    COUNT, Flow, PARCELS, SATELLITE_START, SATELLITES, SOURCE_HALF_START, TETHER_START,
};

const DT: f64 = 1.0 / 120.0;
const HEIGHT: f64 = 8.0;
const EDGE: f64 = 1.65;
const EDGE_SHARE: f64 = 0.36;
const WIDTH: f64 = 2.13125;
const MIN_POOL: f64 = 0.34;
const DIRECTIONS: [f64; 2] = [1.0, -1.0];
const NECK_ROOT: f64 = 0.24;
const NECK_SHARE: f64 = 0.38;
const RECOIL_TIME: f64 = 0.62;
const KICK_HOLD: f64 = 0.13;
const PINCH_SETTLE: f64 = 0.105; // fraction of recoil spent finishing the attached pinch
// The source-side lobe is reserved within the pool's existing wax budget.
// neck_area remains the head's allotment; do not move the source reserve
// through the departing parcel or change the long-running circulation.
const SOURCE_NECK_SHARE: f64 = 0.18;

#[derive(Clone, Copy, PartialEq)]
struct HeightMap {
    height: f64,
    edge: f64,
}

impl HeightMap {
    fn new(height: f64) -> Self {
        Self {
            height,
            edge: (height * EDGE_SHARE).min(EDGE),
        }
    }

    fn for_flight(height: f64) -> Option<Self> {
        // Even a tiny, unretimed canvas needs its projection on a live resize.
        (height != HEIGHT).then(|| Self::new(height))
    }

    fn compensated(&self) -> bool {
        self.height > 2.0 && self.height < HEIGHT
    }

    fn blend(self, authored: f64, compact: f64) -> f64 {
        // Return both speed and contact distance to the authored path as
        // the window shrinks. Both inputs are in displayed units.
        compact + (authored - compact) * (1.0 - ease(2.0, 2.5, self.height))
    }

    fn authored_step(self, start: f64, end: f64) -> f64 {
        // Round the authored speed change at the two projection knees.
        // Shrink the transition with the extra space above the tiny canvas.
        let center = (start + end) * 0.5;
        let distance = center.min(HEIGHT - center);
        let radius = (self.height - 2.0).sqrt();
        let rim = self.edge / EDGE;
        let middle = (self.height - 2.0 * self.edge) / (HEIGHT - 2.0 * EDGE);
        let t = ease(EDGE - radius, EDGE + radius, distance);
        (end - start) * (rim + (middle - rim) * t)
    }

    fn cruise_scale(self) -> f64 {
        // In small windows fade the speed, not the coordinate map. A second
        // map would change the visible pace where the rim meets the middle.
        let gain = ease(2.0, 3.0, self.height);
        self.height / (HEIGHT + (self.height - HEIGHT) * gain)
    }

    fn project(self, y: f64) -> f64 {
        let Self { height, edge } = self;
        match y {
            y if y < EDGE => y * edge / EDGE,
            y if y > HEIGHT - EDGE => height - (HEIGHT - y) * edge / EDGE,
            y => edge + (y - EDGE) * (height - edge * 2.0) / (HEIGHT - EDGE * 2.0),
        }
    }

    fn unproject(self, y: f64) -> f64 {
        let Self { height, edge } = self;
        match y {
            y if y < edge => y * EDGE / edge,
            y if y > height - edge => HEIGHT - (height - y) * EDGE / edge,
            y => EDGE + (y - edge) * (HEIGHT - EDGE * 2.0) / (height - edge * 2.0),
        }
    }
}

// Characteristic radius of a pair, limited by the smaller side without a
// hard minimum that would make changes on the larger side irrelevant.
fn paired_radius(a: f64, b: f64) -> f64 {
    2.0 * a * b / (a + b).max(f64::EPSILON)
}

fn reach_bonus(source: f64, target: f64) -> f64 {
    0.84 * ease(
        0.25,
        0.85,
        paired_radius(0.73 * source.sqrt(), target.sqrt()),
    )
}

fn draw_radius(source_area: f64, head_radius: f64) -> f64 {
    let pool_radius = 0.73 * source_area.sqrt();
    (0.72 * paired_radius(pool_radius, head_radius)).min(head_radius * 0.70)
}

#[derive(Clone, Copy, Default)]
struct Spring {
    displacement: f64,
    velocity: f64,
}

impl Spring {
    fn step(&mut self, equilibrium: f64) {
        // Underdamped quadrupole: viscous drag dissipates the shape oscillation.
        self.velocity += (19.0 * (equilibrium - self.displacement) - 2.8 * self.velocity) * DT;
        self.displacement += self.velocity * DT;
    }
}

#[derive(Clone, Copy)]
struct Pool {
    area: f64,
    readiness: f64,
    ripple: Spring,
    x: f64,
    launches: usize,
}

impl Pool {
    fn resting_lip(self) -> f64 {
        0.18 + 0.24 * self.area.sqrt()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Phase {
    #[default]
    Empty,
    Bud,
    Free,
    Dock,
}

#[derive(Clone, Copy, Default)]
struct Docking {
    progress: f64,
    duration: f64,
    area: f64,
    y: f64,
    vy: f64,
    extents: [f64; 2],
    start_progress: Option<f64>,
}

#[derive(Clone, Copy)]
struct Split {
    source: Pool,
    recoil_step: Option<f64>,
    head: [f64; 2],
    extents: [f64; 2],
    area: f64,
}

#[derive(Clone, Copy, Default)]
struct Parcel {
    phase: Phase,
    area: f64,
    target: f64,
    draw_pace: f64,
    draw_reach: f64,
    neck_reach: f64,
    extension_speed: Option<f64>,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    heat: f64,
    adhesion: f64,
    release: f64,
    strain: Spring,
    neck_area: f64,
    recoil: f64,
    split: Option<Split>,
    neck_root_x: f64,
    side: f64,
    taper: f64,
    waist: f64,
    dock: Docking,
}

impl Parcel {
    fn draw_stretch(self) -> f64 {
        self.draw_reach + 1.42 * (self.adhesion - 0.41)
    }

    fn presentation_y(self, end: usize, y: f64) -> f64 {
        let sign = DIRECTIONS[end];
        let distance = sign * (y - from_end(end, 0.0));
        // Extend the source-side draw in display space, then ease back to
        // ordinary transit. The coordinate map stays monotone, so neither
        // head reverses nor jumps at the break or during recoil.
        let lift = ease(0.32, 1.42, distance) * (1.0 - ease(1.59, 3.42, distance));
        y + sign * self.neck_reach * lift
    }

    fn unpresent_y(self, end: usize, shown: f64) -> f64 {
        // The monotone source lift is bounded by neck_reach. Outside
        // that draw (including ordinary arrivals) the inverse is exact.
        if self.presentation_y(end, shown) == shown {
            return shown;
        }
        let other = shown - DIRECTIONS[end] * self.neck_reach;
        let (mut lo, mut hi) = (shown.min(other), shown.max(other));
        for _ in 0..32 {
            let mid = (lo + hi) * 0.5;
            if self.presentation_y(end, mid) < shown {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lo + hi) * 0.5
    }

    fn advance_free_y(&mut self, end: usize, flight: Option<HeightMap>, previous_kick: f64) {
        let dy = self.vy * DT;
        let release = PINCH_SETTLE + KICK_HOLD / RECOIL_TIME;
        let Some(map) = flight.filter(|_| self.split.is_none() || self.recoil > release) else {
            self.y += dy;
            return;
        };

        let cruise = dy * map.cruise_scale();
        let kick = DIRECTIONS[end] * self.snap_response()[0];
        let start = self.presentation_y(end, self.y) + previous_kick;
        let ordinary = self.presentation_y(end, self.y + dy) + kick;
        let y = map.project(start);
        // After the snap reaches full extension, ease from its displayed
        // tangent to cruise. Recomputing that tangent every tick would
        // inherit a speed jump when the head crosses the projection knee.
        let step = if let Some(split) = &mut self.split {
            let entry = *split.recoil_step.get_or_insert(map.project(ordinary) - y);
            entry + (cruise - entry) * ease(release, 1.0, self.recoil)
        } else {
            cruise
        };
        // Fade the source lift back in as the ends regain their full
        // size, meeting the authored path at nominal height.
        let authored = ease(EDGE / EDGE_SHARE, HEIGHT, map.height);
        let step = if map.height < 2.5 {
            map.blend(map.authored_step(start, ordinary), step)
        } else {
            step
        };
        let shown = y + step + (ordinary - start - step) * authored;
        self.y = self.unpresent_y(end, map.unproject(shown) - kick);
    }

    fn long_draw_goal(self) -> Option<f64> {
        let share = ease(0.87, 0.96, self.target);
        let ordinary = NECK_ROOT + 0.84 * self.draw_stretch();
        (share > 0.0).then_some(ordinary + (0.5 * HEIGHT - ordinary) * share)
    }

    fn presentation_slope(self, end: usize) -> f64 {
        (self.presentation_y(end, self.y + 0.001) - self.presentation_y(end, self.y - 0.001))
            / 0.002
    }

    fn snap_response(self) -> [f64; 2] {
        let Some(split) = self.split else {
            return [0.0; 2];
        };
        // Kick at the visible separation, not at the earlier solver release.
        // A bounded damped pulse carries into the head and settles before
        // ordinary transit. No change to the wax budget or collision clock.
        let t = (self.recoil - PINCH_SETTLE).max(0.0) * RECOIL_TIME;
        let returned = (split.area - self.neck_area).max(0.0) / self.target;
        let impact = ease(0.0, 0.022, returned);
        let energy = split.area.sqrt() * impact * (-4.6 * t).exp() * (1.0 - ease(0.27, 0.51, t));
        [
            0.25 * split.area.sqrt() * impact * (1.0 - ease(KICK_HOLD, 0.51, t)),
            0.33 * energy * (22.0 * t).sin(),
        ]
    }

    fn shown_extents(self) -> [f64; 2] {
        let [rx, ry] = self.extents();
        if self.phase != Phase::Bud && self.neck_area == 0.0 {
            return [rx, ry];
        }
        // Draw length belongs to the connector. Wax moving into it scales
        // the head in both axes instead of stretching the head itself.
        let radius = (rx * ry).sqrt();
        let free = ease(0.60, 1.0, self.recoil);
        if free == 0.0 || radius == 0.0 {
            return [radius, radius];
        }
        let aspect = (0.5 * free * (ry / rx).ln()).exp();
        [radius / aspect, radius * aspect]
    }

    fn extents(self) -> [f64; 2] {
        if self.phase == Phase::Dock {
            // Draw the nose into the lip separately. Resizing both axes by
            // the same amount preserves the approaching body's plump shape.
            let remaining = (self.area / self.dock.area).sqrt();
            return self.dock.extents.map(|extent| extent * remaining);
        }
        let radius = (self.area - self.neck_area).max(0.0).sqrt();
        let strain = if self.phase == Phase::Bud || self.recoil > 0.0 && self.release > 0.035 {
            self.strain.displacement.clamp(-0.15, 0.13)
        } else {
            self.strain.displacement.clamp(-0.68, 0.70)
        };
        let elongation = strain.exp();
        [radius / elongation, radius * elongation]
    }
}

#[derive(Clone, Copy, Default)]
struct Satellite {
    area: f64,
    end: usize,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    lane: f64,
}

#[derive(Clone, Copy, Default)]
struct Ejecta([Satellite; SATELLITES]);

impl Ejecta {
    fn launch(
        &mut self,
        end: usize,
        [x, y]: [f64; 2],
        side: f64,
        outward: f64,
        impulse: f64,
        available: f64,
    ) -> f64 {
        if impulse < 0.48 || available < 0.014 {
            return 0.0;
        }
        let Some(slot) = self.0.iter_mut().find(|s| s.area == 0.0) else {
            return 0.0;
        };
        let strength = ease(0.48, 1.4, impulse);
        let area = (0.014 + 0.026 * strength).min(available);
        *slot = Satellite {
            area,
            end,
            x,
            y,
            vx: side * (0.98 + 1.04 * strength),
            vy: DIRECTIONS[end] * outward * (1.0 + 0.29 * strength),
            lane: (x + side * 0.26).clamp(-0.68, 0.68),
        };
        area
    }

    fn step(&mut self, pool: &mut [Pool; 2]) {
        for s in self.0.iter_mut().filter(|s| s.area > 0.0) {
            let sign = DIRECTIONS[s.end];
            s.vx += (3.5 * (s.lane - s.x) - 2.7 * s.vx) * DT;
            s.vy += (-1.72 * sign - 1.28 * s.vy) * DT;
            s.x += s.vx * DT;
            s.y += s.vy * DT;
            // Keep the entire droplet alive until it passes behind the rim,
            // even on a compact canvas where end positions compress.
            if sign * (s.y - from_end(s.end, 0.0)) < -1.85 * s.area.sqrt() - 0.07 {
                pool[s.end].area += s.area;
                *s = Satellite::default();
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Tank {
    pool: [Pool; 2],
    parcel: [Parcel; PARCELS],
    side: f64,
    ejecta: Ejecta,
    pressed: [[bool; PARCELS]; PARCELS],
    flight: Option<HeightMap>,
}

impl Default for Tank {
    fn default() -> Self {
        Self {
            pool: [
                Pool {
                    area: 1.47,
                    readiness: 0.63,
                    ripple: Spring::default(),
                    x: -0.19,
                    launches: 0,
                },
                Pool {
                    area: 1.43,
                    readiness: 0.16,
                    ripple: Spring::default(),
                    x: 0.14,
                    launches: 0,
                },
            ],
            parcel: [Parcel::default(); PARCELS],
            side: -1.0,
            ejecta: Ejecta::default(),
            pressed: [[false; PARCELS]; PARCELS],
            flight: None,
        }
    }
}

fn from_end(index: usize, distance: f64) -> f64 {
    if index == 0 {
        distance
    } else {
        HEIGHT - distance
    }
}

fn ease(start: f64, end: f64, value: f64) -> f64 {
    let t = ((value - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Tank {
    fn set_flight(&mut self, flight: Option<HeightMap>) {
        if self.flight != flight {
            let previous = self.flight;
            self.flight = flight;
            for (slot, p) in self.parcel.iter_mut().enumerate() {
                if p.phase == Phase::Dock {
                    // Rebase only the remaining pull. The contact and wax
                    // transfer keep their original progress and deadline.
                    p.dock.y = p.presentation_y(slot % 2, p.y);
                    // Unretimed flights store velocity in authored units.
                    // Once rebased, the pull always runs in display space.
                    if let Some(map) = previous.filter(|m| !m.compensated())
                        && p.dock.start_progress.is_none()
                    {
                        let y = p.dock.y;
                        p.vy = (map.project(y) - map.project(y - p.vy * DT)) / DT;
                    }
                    p.dock.start_progress = Some(p.dock.progress);
                    p.dock.vy = p.vy;
                }
            }
        }
    }

    fn launch(&mut self, i: usize) {
        let [main, trailing] = [self.parcel[i], self.parcel[i + 2]];
        // At most one drawing neck per reservoir. The smaller bud can draw
        // only after the leading parcel clears the mouth and frees that neck.
        if main.phase == Phase::Bud || trailing.phase == Phase::Bud {
            return;
        }
        let source = &mut self.pool[i];
        let direction = DIRECTIONS[i];
        let available = source.area - MIN_POOL - 1e-7;
        let follower = main.phase != Phase::Empty;
        // One stable adhesion value for the whole draw and release. The two
        // ends have staggered cycles, so they don't thin and snap in unison.
        let cycle = source.launches + i;
        let adhesion: f64 = if follower {
            [0.07, 0.55, 0.37, 0.69, 0.48][cycle % 5]
        } else if source.launches == 0 {
            0.41
        } else {
            [0.39, 0.89, 0.21, 0.92, 0.25, 0.64][cycle % 6]
        };
        let target = if follower {
            // Periodically let returned wax collect into one large lobe,
            // rather than spending the reserve on a second small bud.
            let gathering = source.launches > 1 && (source.launches + i) % 4 == 3;
            if trailing.phase != Phase::Empty
                || main.neck_area > 0.0
                || direction * (main.y - from_end(i, 2.02)) < main.extents()[1] * 0.35
                || source.readiness < 0.49
                || gathering
            {
                return;
            }
            let target = (available * 0.74).min([0.19, 0.35, 0.25, 0.42][cycle % 4]);
            if target < 0.14 {
                return;
            }
            target
        } else {
            let readiness = if source.launches == 0 { 0.72 } else { 0.60 };
            if available < 0.34 || source.readiness < readiness {
                return;
            }
            let caps = [0.90, 0.56, 0.97, 0.70];
            let cap = if source.launches == 0 {
                [0.5723, 0.5244][i]
            } else {
                caps[(source.launches - 1 + i) % caps.len()] + 0.24 * (adhesion - 0.56).max(0.0)
                    - 0.22 * (0.55 - adhesion).max(0.0)
            };
            available.min(cap)
        };
        if !follower && i == 0 {
            self.side = -self.side;
        }
        let side = if follower {
            -main.side
        } else {
            self.side * direction
        };
        let slot = i + if follower { 2 } else { 0 };
        self.parcel[slot] = Parcel {
            phase: Phase::Bud,
            target,
            draw_pace: if follower {
                [1.10, 0.68, 0.87, 0.72][cycle % 4]
            } else if source.launches == 0 {
                1.0
            } else {
                [1.10, 0.76, 1.19, 0.83, 1.02, 0.89][(cycle - 1) % 6]
            },
            draw_reach: if follower {
                [1.10, 1.88, 1.54, 2.06][cycle % 4]
            } else {
                1.55 + 0.35 * (target - 0.58).max(0.0)
            },
            neck_reach: reach_bonus(source.area - target, target),
            x: source.x * 0.35 + side * if follower { 0.38 } else { 0.24 },
            y: from_end(i, 0.24),
            heat: 1.0,
            adhesion,
            side,
            taper: 0.08,
            waist: 0.03,
            ..Parcel::default()
        };
        if !follower {
            source.launches += 1;
        }
        source.readiness = if follower { 0.28 } else { 0.19 };
    }

    fn step(&mut self) {
        self.interact();
        for i in 0..self.pool.len() {
            let thermal_rate = [0.38, 0.26][i];
            let source = &mut self.pool[i];
            source.readiness += (1.0 - source.readiness) * thermal_rate * DT;
            source.ripple.step(0.0);
            source.x *= 1.0 - 0.56 * DT;
        }
        // Make new admissions before retirement; a slot is empty for at
        // least one publication boundary before another lobe owns it.
        for i in 0..self.pool.len() {
            self.launch(i);
        }
        let mut reserved = [0.0; 2];
        for (slot, p) in self
            .parcel
            .iter()
            .enumerate()
            .filter(|(_, p)| p.phase == Phase::Bud)
        {
            reserved[slot % 2] += p.target - p.area;
        }
        for (slot, p) in self.parcel.iter_mut().enumerate() {
            let i = slot % 2;
            let direction = DIRECTIONS[i];
            let receiver = 1 - i;
            let follower = slot >= 2;
            let [taper, waist] = match p.phase {
                Phase::Bud => [0.08, 0.03],
                Phase::Free => [0.10, 0.04],
                _ => [-0.11, 0.025],
            };
            p.taper += (taper - p.taper) * 5.5 * DT;
            p.waist += (waist - p.waist) * 5.5 * DT;
            match p.phase {
                Phase::Empty => {}
                Phase::Bud => {
                    // Pressure supplies the swelling lobe. As its extension
                    // increases, the capillary tether thins until it breaks.
                    let source = &mut self.pool[i];
                    let rate = if follower {
                        0.128
                    } else {
                        [0.154_f64, 0.165][i].max(p.target / 4.55)
                    } * (1.15 - 0.32 * p.adhesion)
                        * p.draw_pace;
                    let mass = (DT * rate).min(p.target - p.area);
                    p.area += mass;
                    source.area -= mass;
                    let fill = p.area / p.target;
                    let stretch = p.draw_stretch();
                    // The parcel owns both the head and the neck. Late in
                    // the draw, wax moves from the head into the extension.
                    p.neck_area = p.area * NECK_SHARE * fill.powi(5);
                    p.neck_root_x = source.x * 0.68 + p.side * 0.22;
                    let travel = if follower {
                        fill.powf(1.45)
                    } else {
                        fill * fill
                    };
                    let goal = from_end(i, NECK_ROOT + stretch * travel);
                    let extension = direction * (p.y - from_end(i, NECK_ROOT));
                    let tension = p.neck_area / p.target * extension.max(0.0) * 0.72;
                    let long_goal = p.long_draw_goal();
                    if let Some(speed) = p.extension_speed {
                        // The extra leg spends time, not speed. Reuse the
                        // visible speed at the end of the ordinary draw and
                        // account for the source-local coordinate mapping.
                        p.vy = direction * speed / p.presentation_slope(i);
                    } else {
                        p.vy += (20.0 * (goal - p.y) - 7.2 * p.vy - direction * tension) * DT;
                    }
                    p.y += p.vy * DT;
                    p.strain.step(0.095 * fill * fill);
                    if fill >= 1.0 {
                        let speed = direction * p.vy * p.presentation_slope(i);
                        if speed > 0.05
                            && long_goal
                                .is_some_and(|goal| direction * (p.y - from_end(i, goal)) < 0.0)
                        {
                            p.extension_speed.get_or_insert(speed);
                            continue;
                        }
                        p.phase = Phase::Free;
                        p.release = 1.0;
                        source.ripple.velocity -= 0.54;
                        let recoil =
                            p.area.sqrt() * (1.05 + 0.36 * (p.adhesion - 0.41) + 0.18 * tension);
                        if !follower && p.area > 0.48 {
                            if p.adhesion >= 0.60 {
                                // A sticky split sometimes leaves a bead on the
                                // back of the snapped tail. It falls toward the
                                // source while the larger head keeps moving out.
                                let [rx, ry] = p.extents();
                                let y = p.y - direction * (ry + 0.20);
                                let area = self.ejecta.launch(
                                    i,
                                    [p.x - p.side * rx * 0.52, y],
                                    -p.side,
                                    -0.65,
                                    recoil,
                                    (p.neck_area * 0.19).min(0.04),
                                );
                                p.area -= area;
                                p.neck_area -= area;
                            } else {
                                source.area -= self.ejecta.launch(
                                    i,
                                    [source.x - p.side * 0.29, from_end(i, 0.13)],
                                    -p.side,
                                    2.32,
                                    recoil,
                                    (source.area - MIN_POOL - 1e-7).min(0.040),
                                );
                            }
                        }
                        p.split = Some(Split {
                            source: *source,
                            recoil_step: None,
                            head: [p.x, p.y],
                            extents: p.shown_extents(),
                            area: p.neck_area,
                        });
                    }
                }
                Phase::Free => {
                    let previous_kick = direction * p.snap_response()[0];
                    if p.neck_area > 0.0 {
                        let previous = p.neck_area;
                        let before = 1.0 - ease(PINCH_SETTLE, 1.0, p.recoil);
                        p.recoil = (p.recoil + DT / RECOIL_TIME).min(1.0);
                        let retained = 1.0 - ease(PINCH_SETTLE, 1.0, p.recoil);
                        p.neck_area = if retained > 0.0 {
                            previous * (retained / before)
                        } else {
                            0.0
                        };
                        let released = previous - p.neck_area;
                        // These are head-side units only. The source reserve
                        // shrinks in place as its tip retracts into the pool.
                        let reclaimed = released / p.target;
                        p.vy += direction * 0.55 * reclaimed;
                        p.strain.velocity -= 1.75 * reclaimed;
                        if p.neck_area == 0.0 {
                            p.split = None;
                        }
                    }
                    p.heat += (0.46 - p.heat) * 0.112 * DT;
                    // Larger bodies relax toward a lower cruising speed, but
                    // retain their momentum longer. The neck unloads over a
                    // few fixed steps instead of teleporting the detached wax.
                    let heft = ((p.area - 0.17) / 0.62).clamp(0.0, 1.0);
                    let cruise = (0.49 + 0.55 * (1.0 - heft).powi(3)) * (1.0 - 0.23 * p.adhesion);
                    let response = 1.85 - 0.91 * heft;
                    let thermal = 0.70 + 0.30 * p.heat;
                    let kick = (0.13 + 1.28 * (1.0 - heft).powi(2) * (1.0 - 0.80 * p.adhesion))
                        * p.release;
                    p.vy +=
                        ((direction * cruise * thermal - p.vy) * response + direction * kick) * DT;
                    p.release *= 1.0 - 2.85 * DT;
                    let lane = if follower { 0.48 } else { 0.28 };
                    p.vx += ((p.side * lane - p.x) * 1.24 - 1.28 * p.vx) * DT;
                    p.x += p.vx * DT;
                    let flight = self.flight.filter(HeightMap::compensated);
                    let previous_y = p.presentation_y(i, p.y) + previous_kick;
                    p.advance_free_y(i, flight, previous_kick);
                    p.strain.step(0.11 * p.vy.abs());
                    // Catch the leading tip before contact. Wax is still owned
                    // by the parcel until it has stretched into the receiver.
                    let reach = 0.14 + 0.15 * p.area.min(1.0);
                    let lip = from_end(receiver, self.pool[receiver].resting_lip());
                    let extents = p.extents();
                    let contact = lip - direction * (extents[1] + reach);
                    let shown = p.presentation_y(i, p.y);
                    let gap = if let Some(map) = flight {
                        let fit = (map.height / 3.0).min(1.0);
                        let compact = map.project(lip) - direction * (extents[1] + reach) * fit;
                        map.project(shown) - map.blend(map.project(contact), compact)
                    } else {
                        p.y - contact
                    };
                    if p.neck_area == 0.0 && direction * gap >= 0.0 {
                        if let Some(map) = flight {
                            p.vy = (map.project(shown) - map.project(previous_y)) / DT;
                        }
                        p.dock = Docking {
                            progress: 0.0,
                            duration: 1.65 + 1.36 * p.area.sqrt(),
                            area: p.area,
                            y: shown,
                            vy: p.vy,
                            extents,
                            start_progress: None,
                        };
                        p.phase = Phase::Dock;
                    }
                }
                Phase::Dock => {
                    let pool = &mut self.pool[receiver];
                    let previous = p.dock.progress;
                    p.dock.progress = (previous + DT / p.dock.duration).min(1.0);
                    let dock = p.dock;
                    let u = dock.progress;
                    // Carry incoming velocity into a monotone pull. Only a
                    // resize changes the start of the curve, not the deadline.
                    let goal = from_end(receiver, -0.34);
                    let metric = self
                        .flight
                        .filter(|m| m.compensated() || dock.start_progress.is_some());
                    let project = |y| metric.map_or(y, |map| map.project(y));
                    let start_progress = dock.start_progress.unwrap_or(0.0);
                    let remaining = 1.0 - start_progress;
                    let t = (u - start_progress) / remaining;
                    let start = project(dock.y);
                    let travel = project(goal) - start;
                    let entry = if travel == 0.0 {
                        0.0
                    } else {
                        (dock.vy * dock.duration * remaining / travel).max(0.0)
                    };
                    let pull = if dock.start_progress.is_some() && entry > 3.0 {
                        // Less room than a monotone cubic needs after shrinking.
                        // Match the incoming slope without overshooting the lip.
                        1.0 - (1.0 - t).powf(entry)
                    } else {
                        ease(0.0, 1.0, t) + entry.min(3.0) * t * (1.0 - t).powi(2)
                    };
                    let y = start + travel * pull;
                    p.vy = (y - project(p.presentation_y(i, p.y))) / DT;
                    p.y = p.unpresent_y(i, metric.map_or(y, |map| map.unproject(y)));
                    let grip = ease(0.0, 0.27, u);
                    p.vx += (3.8 * grip * (pool.x - p.x) - (1.24 + grip * 3.4) * p.vx) * DT;
                    p.x += p.vx * DT;
                    let remaining = dock.area * (1.0 - ease(0.23, 0.92, u));
                    let mass = p.area - remaining;
                    p.area = remaining;
                    pool.area += mass;
                    // Distribute the impact over the contact, not the first
                    // approach tick. After the pulse the lip rebounds freely.
                    let impact = ease(0.24, 0.43, u) - ease(0.24, 0.43, previous);
                    pool.ripple.velocity += p.vy.abs() * (dock.area * impact * 2.45 + mass * 0.9);
                    pool.x += (p.x - pool.x) * mass * 0.72;
                    if previous < 0.43 && u >= 0.43 && dock.area > 0.46 {
                        let side = if p.x >= pool.x { -1.0 } else { 1.0 };
                        pool.area -= self.ejecta.launch(
                            receiver,
                            [pool.x + side * 0.29, from_end(receiver, 0.13)],
                            side,
                            2.48,
                            dock.area * p.vy.abs() * 1.35,
                            pool.area - MIN_POOL - reserved[receiver] - 1e-7,
                        );
                    }
                    if remaining == 0.0 {
                        *p = Parcel::default();
                    }
                }
            }
        }
        self.ejecta.step(&mut self.pool);
    }

    fn interact(&mut self) -> f64 {
        let mut deepest = 0.0_f64;
        for slot in 1..PARCELS {
            let (left, right) = self.parcel.split_at_mut(slot);
            let b = &mut right[0];
            for (index, a) in left.iter_mut().enumerate() {
                let closing = (b.vy - a.vy) * (a.y - b.y).signum();
                let overlap = Self::squeeze(a, b);
                deepest = deepest.max(overlap);
                if overlap <= 0.05 {
                    self.pressed[index][slot] = false;
                } else if overlap > 0.30
                    && closing > 0.91
                    && a.area.min(b.area) > 0.34
                    && !self.pressed[index][slot]
                {
                    // Charge the strongest part of a single squeeze, not
                    // each successive frame of the same encounter.
                    self.pressed[index][slot] = true;
                    let parent = if a.area > b.area { &mut *a } else { &mut *b };
                    let end = usize::from(parent.y > HEIGHT * 0.5);
                    let side = if parent.x > 0.13 {
                        -1.0
                    } else if parent.x < -0.13 {
                        1.0
                    } else {
                        parent.side
                    };
                    let [rx, ry] = parent.extents();
                    parent.area -= self.ejecta.launch(
                        end,
                        [
                            parent.x + side * rx * 0.52,
                            parent.y - DIRECTIONS[end] * ry * 0.28,
                        ],
                        side,
                        -0.46,
                        closing * overlap * 1.45,
                        0.045 * parent.area,
                    );
                }
            }
        }
        deepest
    }

    fn squeeze(a: &mut Parcel, b: &mut Parcel) -> f64 {
        if a.phase != Phase::Free || b.phase != Phase::Free {
            return 0.0;
        }
        let [ax, ay] = a.extents();
        let [bx, by] = b.extents();
        let offset_y = (b.y - a.y) / (ay + by);
        let offset_x = (a.x - b.x) / (ax + bx);
        let overlap = (1.0 - offset_y * offset_y - offset_x * offset_x).max(0.0);
        if overlap == 0.0 {
            return 0.0;
        }
        // The squeezed carrier liquid pushes the two bulbs sideways. Equal
        // and opposite impulses exchange momentum; both silhouettes yield.
        let side = if offset_x.abs() < 0.03 {
            a.side
        } else {
            offset_x.signum()
        };
        // Smaller drops yield without being flung away by large lobes.
        let weight = (a.area.min(b.area) / 0.45).min(1.0);
        let impulse = 1.95 * overlap * DT * weight;
        a.vx += side * impulse / a.area;
        b.vx -= side * impulse / b.area;
        let squeeze = (a.vy - b.vy) * overlap * DT * 0.39 * weight;
        a.vy -= squeeze / a.area;
        b.vy += squeeze / b.area;
        a.strain.velocity += 4.0 * overlap * DT;
        b.strain.velocity += 3.2 * overlap * DT;
        overlap
    }

    fn shapes(self, width: f64, height: f64) -> WaxFrame {
        // Keep the profile's units independent of DPI. Shorter screens lose
        // travel room before they lose shape size; the two ends stay seated.
        let projection = HeightMap::new(height);
        let map_y = |y| projection.project(y);
        let map_x = |x: f64| x * (width / WIDTH).min(1.0);
        // Compact previews need enough liquid around a free bulb to show motion.
        // Above this small-window limit, object size is independent of the crop.
        let fit = (width / 1.42).min(height / 3.0).min(1.0);
        let mut flows = [Flow::default(); COUNT];
        let mut head_strain = [0.0; PARCELS];
        let pool_shape = |i: usize, pool: Pool, held: f64| {
            let sign = DIRECTIONS[i];
            let stretch = pool.ripple.displacement.clamp(-0.37, 0.37).exp();
            let bulk = pool.area - held.min(pool.area * 0.14);
            let rest_rx = (bulk * [2.64, 2.23][i]).sqrt();
            let rest_ry = bulk / rest_rx * [1.55, 1.73][i];
            shape(
                map_x(pool.x),
                map_y(from_end(i, Pool { area: bulk, ..pool }.resting_lip()))
                    - sign * rest_ry * fit,
                rest_rx * stretch * fit,
                rest_ry / stretch * fit,
                [pool.x * 0.17, -pool.x * 0.19, sign * 0.11, 0.0],
            )
        };
        for (i, flow) in flows[..2].iter_mut().enumerate() {
            let held =
                SOURCE_NECK_SHARE * (self.parcel[i].neck_area + self.parcel[i + 2].neck_area);
            *flow = pool_shape(i, self.pool[i], held);
        }
        let face = |flow: Flow, normal: f64| {
            let [x, y, rx, ry] = flow.bounds.map(f64::from);
            [
                x + normal * rx * f64::from(flow.contour[0]),
                y + normal * ry,
            ]
        };
        for (slot, p) in self.parcel.into_iter().enumerate() {
            let i = slot % 2;
            let sign = DIRECTIONS[i];
            if p.phase == Phase::Empty {
                continue;
            }
            let [rx, ry] = p.shown_extents();
            let limit = width * 0.47;
            let x = map_x(p.x).clamp(-limit, limit);
            let [kick, bounce] = p.snap_response();
            let y = map_y(p.presentation_y(i, p.y) + sign * kick);
            // Only returned wax can perturb the head. There is no axial
            // head warp during the attached pull.
            let strain = bounce.clamp(-0.10, 0.15);
            head_strain[slot] = strain as f32;
            let tail_height = ry * fit * (1.0 + strain);
            flows[2 + slot] = shape(
                x,
                y,
                rx * fit,
                ry * fit,
                [
                    (p.vx * 0.29 + p.side * 0.10) * sign,
                    p.vx * -0.19,
                    p.taper * sign,
                    p.waist,
                ],
            );
            if let Some(split) = p.split.filter(|_| p.recoil >= PINCH_SETTLE) {
                let source = face(flows[i], sign);
                let head = [face(flows[2 + slot], -sign)[0], y - sign * tail_height];
                let root_y = map_y(from_end(i, NECK_ROOT)) - sign * (1.0 - fit) * 0.12;
                let [start_x, start_y] = split.head;
                let start_x = map_x(start_x).clamp(-limit, limit);
                let start_y = map_y(p.presentation_y(i, start_y));
                let root_x = map_x(p.neck_root_x);
                let span = (start_y - root_y).abs();
                let old_rim = face(
                    pool_shape(i, split.source, split.area * SOURCE_NECK_SHARE),
                    sign,
                )[1];
                let old_head_face = start_y - sign * split.extents[1] * fit;
                let t = ((old_rim + old_head_face - root_y - start_y) / span.max(0.0001))
                    .clamp(-0.83, 0.83);
                // Start both tips at the same waist and spine used while attached.
                let cut = [
                    (root_x + start_x) * 0.5
                        + (start_x - root_x) * 0.5 * sign * t * (1.5 - 0.5 * t * t),
                    (root_y + start_y + t * span) * 0.5,
                ];
                let scale = (split.area * fit / (0.68 * span + 0.29 * fit))
                    .min(split.extents[0] * 0.53)
                    * fit;
                let pull = 1.0 - (1.0 - ((p.recoil - PINCH_SETTLE) / 0.53).min(1.0)).powi(2);
                flows[SOURCE_HALF_START + slot] = recoil_half(source, cut, sign, scale, fit, pull);
                flows[TETHER_START + slot] = recoil_half(head, cut, -sign, scale, fit, pull);
            } else if p.neck_area > 0.0 {
                let root = map_y(from_end(i, NECK_ROOT)) - sign * (1.0 - fit) * 0.12;
                let anchor = map_x(p.neck_root_x);
                let radius = draw_radius(self.pool[i].area, rx);
                let head_face = y - sign * tail_height;
                let source_face = face(flows[i], sign)[1];
                let exposed_waist = (source_face + head_face) * 0.5;
                let gap = sign * (head_face - source_face);
                // Thin by exposed extension, not by the percentage of wax
                // drawn. The size-dependent reach leaves room for a broad
                // bridge to age naturally into the final filament.
                let break_distance =
                    (NECK_ROOT + 0.94 * p.draw_stretch()).max(p.long_draw_goal().unwrap_or(0.0));
                let break_y = from_end(i, break_distance);
                let break_center = map_y(p.presentation_y(i, break_y));
                let break_gap = sign * (break_center - source_face) - tail_height;
                let extension = gap / break_gap.max(0.26 * fit);
                let pinch = 0.04
                    + 0.84 * ease(0.12, 1.0, extension).powf(1.8)
                    + 0.04 * ease(0.0, PINCH_SETTLE, p.recoil);
                flows[TETHER_START + slot] = tether(
                    [anchor, root],
                    [x, y],
                    radius * fit,
                    fit,
                    [exposed_waist, pinch],
                );
            } else if p.phase == Phase::Dock {
                let receiver = 1 - i;
                let pool = self.pool[receiver];
                let u = p.dock.progress;
                let root = map_y(from_end(receiver, 0.10));
                let anchor = map_x(pool.x);
                let radius = (0.085 + 0.17 * p.dock.area.sqrt())
                    * ease(0.02, 0.32, u)
                    * (p.area / p.dock.area).sqrt()
                    * ease(0.05 * fit, 0.42 * fit, (root - y) * sign);
                let exposed_waist = (face(flows[receiver], -sign)[1] + y + sign * ry * fit) * 0.5;
                flows[TETHER_START + slot] = tether(
                    [anchor, root],
                    [x, y],
                    radius * fit,
                    fit,
                    [exposed_waist, 0.0],
                );
            }
        }
        for (slot, drop) in self
            .ejecta
            .0
            .into_iter()
            .enumerate()
            .filter(|(_, s)| s.area > 0.0)
        {
            let radius = drop.area.sqrt() * fit;
            let stretch = (1.0 + 0.13 * drop.vy.abs()).min(1.28);
            flows[SATELLITE_START + slot] = shape(
                map_x(drop.x),
                map_y(drop.y),
                radius / stretch,
                radius * stretch,
                [drop.vx * 0.18, 0.0, -0.11 * drop.vy.clamp(-1.0, 1.0), 0.0],
            );
        }
        WaxFrame { flows, head_strain }
    }
}

fn recoil_half(
    [x, y]: [f64; 2],
    cut: [f64; 2],
    sign: f64,
    width: f64,
    fit: f64,
    pull: f64,
) -> Flow {
    let root = y - sign * 0.23 * fit;
    let tip_x = cut[0] + (x - cut[0]) * pull;
    let start = cut[1] - sign * 0.075 * fit;
    let tip = start + (root - start) * pull;
    let len = sign * (tip - root);
    let visible = sign * (tip - y);
    if visible <= 0.0 {
        return Flow::default();
    }
    let cap = 0.12 * fit;
    let radius = (width * 1.46).min(0.22 * fit) * ease(0.0, 0.16 * fit, visible);
    shape(
        (x + tip_x) * 0.5,
        (root + tip) * 0.5,
        radius,
        0.5 * len + cap,
        [(tip_x - x) * 0.5 * sign, sign * 2.0, cap, pull],
    )
}

fn tether([ax, ay]: [f64; 2], [bx, by]: [f64; 2], rx: f64, fit: f64, waist: [f64; 2]) -> Flow {
    let dy = (by - ay) * 0.5;
    let cap = 0.16 * fit;
    // The cap starts at each bearing. Do not reconstruct shear by dividing
    // by the neck width, which can vanish at separation.
    let offset = (bx - ax) * 0.5 * dy.signum();
    let center = (ay + by) * 0.5;
    shape(
        (ax + bx) * 0.5,
        center,
        rx,
        dy.abs() + cap,
        [offset, waist[1], cap, waist[0] - center],
    )
}

fn shape(x: f64, y: f64, rx: f64, ry: f64, contour: [f64; 4]) -> Flow {
    Flow {
        bounds: [x, y, rx, ry].map(|v| v as f32),
        contour: contour.map(|v| v as f32),
    }
}

/// Fixed step state is retained by the live renderer. Deterministic headless
/// renders can seek from the same seed, independent of frame pacing or DPI.
#[derive(Clone, Default)]
pub struct Timeline {
    tick: u64,
    tank: Tank,
}

#[derive(Debug, PartialEq)]
pub struct WaxFrame {
    pub flows: [Flow; COUNT],
    pub head_strain: [f32; PARCELS],
}

impl Timeline {
    pub fn sample(&mut self, seconds: f64, width: f64, height: f64) -> WaxFrame {
        self.sample_with_flight(seconds, width, height, HeightMap::for_flight(height))
    }

    #[cfg(test)]
    pub(crate) fn sample_nominal_pose(seconds: f64, width: f64, height: f64) -> WaxFrame {
        Self::default().sample_with_flight(seconds, width, height, None)
    }

    fn sample_with_flight(
        &mut self,
        seconds: f64,
        width: f64,
        height: f64,
        flight: Option<HeightMap>,
    ) -> WaxFrame {
        let time = seconds.max(0.0) / DT;
        let tick = time.floor() as u64;
        if tick < self.tick {
            *self = Self::default();
        }
        if self.tick == 0 {
            self.tank.set_flight(flight);
        }
        while self.tick < tick {
            self.tank.step();
            self.tick += 1;
        }
        // A live resize keeps the current pose, owns only future steps, and
        // never replays the session just to change its logical extent.
        self.tank.set_flight(flight);
        let first = self.tank.shapes(width, height);
        let alpha = time.fract() as f32;
        if alpha < 1e-5 {
            return first;
        }
        let mut next = self.tank;
        next.step();
        let cuts: [bool; PARCELS] = std::array::from_fn(|slot| {
            self.tank.parcel[slot].recoil < PINCH_SETTLE && next.parcel[slot].recoil >= PINCH_SETTLE
        });
        let next = next.shapes(width, height);
        let lerp = |x: f32, y: f32| x + alpha * (y - x);
        let flows = std::array::from_fn(|i| {
            let [mut a, mut b] = [first.flows[i], next.flows[i]];
            let tether = (TETHER_START..SATELLITE_START).contains(&i);
            if tether && cuts[(i - TETHER_START) % PARCELS] {
                // The contour payload changes meaning at rupture. Publish
                // both halves together at the cut tick; never interpolate
                // a pinch into a signed tip direction.
                return a;
            }
            // Spatially place a new/retired zero-area body at its last/next
            // center before interpolation; do not sweep it through the tank.
            if a.bounds[2] == 0.0 {
                a.bounds[..2].copy_from_slice(&b.bounds[..2]);
                if tether && b.contour[1].abs() > 1.0 {
                    a.contour = b.contour;
                }
            }
            if b.bounds[2] == 0.0 {
                b.bounds[..2].copy_from_slice(&a.bounds[..2]);
                if tether && a.contour[1].abs() > 1.0 {
                    b.contour = a.contour;
                }
            }
            Flow {
                bounds: std::array::from_fn(|j| lerp(a.bounds[j], b.bounds[j])),
                contour: std::array::from_fn(|j| lerp(a.contour[j], b.contour[j])),
            }
        });
        WaxFrame {
            flows,
            head_strain: std::array::from_fn(|i| lerp(first.head_strain[i], next.head_strain[i])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPACT_HEIGHT: f64 = 1005.0 / 320.0;

    #[test]
    fn a_pixel_of_height_does_not_skip_part_of_the_first_flight() {
        for pixels in [640.0, 800.0, 960.0] {
            let arrivals = [pixels - 1.0, pixels, pixels + 1.0].map(|height| {
                let mut live = Timeline::default();
                let mut first = [0_i32; 2];
                for tick in 1..25 * 120 {
                    live.sample((tick as f64 + 1e-8) * DT, WIDTH, height / 320.0);
                    for (end, arrival) in first.iter_mut().enumerate() {
                        if *arrival == 0 && live.tank.parcel[end].phase == Phase::Dock {
                            *arrival = tick;
                        }
                    }
                }
                assert!(!first.contains(&0));
                first
            });
            for end in 0..2 {
                assert!(
                    arrivals
                        .iter()
                        .all(|pair| (pair[end] - arrivals[1][end]).abs() <= 4),
                    "{pixels}: {arrivals:?}"
                );
            }
        }
    }

    #[test]
    fn small_window_cruise_does_not_step_at_the_rim() {
        let height = 800.0 / 320.0;
        for (end, sign) in DIRECTIONS.into_iter().enumerate() {
            let speed = |height, distance| {
                let map = HeightMap::new(height);
                let mut p = Parcel {
                    phase: Phase::Free,
                    y: from_end(end, distance),
                    vy: 0.5 * sign,
                    ..Parcel::default()
                };
                let before = map.project(p.y);
                p.advance_free_y(end, HeightMap::for_flight(height), 0.0);
                sign * (map.project(p.y) - before) / DT
            };
            let middle = speed(height, 6.30);
            let rim = speed(height, 6.40);
            assert!((middle - rim).abs() < 1e-6, "{middle} vs {rim}");
            assert!(middle > 0.5 * height / HEIGHT && middle < 0.5);
            // The partial fade still rounds the corner over many ticks.
            let fading = 720.0 / 320.0;
            let knee = HEIGHT - EDGE;
            let change = speed(fading, knee) - speed(fading, knee - 0.5 * DT);
            assert!(change.abs() < 0.01, "change at knee: {change}");
        }
    }

    #[test]
    fn small_window_resize_preserves_docking_speed_and_deadline() {
        let small = 800.0 / 320.0;
        for (from, to) in [
            (COMPACT_HEIGHT, small),
            (small, COMPACT_HEIGHT),
            (small, 1.0),
        ] {
            for (end, sign) in DIRECTIONS.into_iter().enumerate() {
                let mut tank = Tank {
                    flight: HeightMap::for_flight(from),
                    ..Tank::default()
                };
                let mut p = Parcel {
                    phase: Phase::Free,
                    area: 0.46,
                    y: from_end(end, 6.95),
                    vy: 0.5 * sign,
                    ..Parcel::default()
                };
                p.dock = Docking {
                    area: p.area,
                    progress: 0.2,
                    duration: 2.5,
                    y: p.y,
                    vy: p.vy,
                    extents: p.extents(),
                    ..Docking::default()
                };
                p.phase = Phase::Dock;
                tank.parcel[end] = p;
                tank.set_flight(HeightMap::for_flight(to));
                let center = |t: Tank| f64::from(t.shapes(WIDTH, to).flows[2 + end].bounds[1]);
                let before = center(tank);
                tank.step();
                let speed = sign * (center(tank) - before) / DT;
                assert!((speed - 0.5).abs() < 0.02, "{from} -> {to}: {speed}");
                assert_eq!(tank.parcel[end].dock.progress, 0.2 + DT / 2.5);
                assert_eq!(tank.parcel[end].dock.duration, 2.5);
            }
        }
    }

    #[test]
    fn ordinary_contacts_shed_few_owned_drops_from_both_rims_and_open_wax() {
        let mut tank = Tank::default();
        let mut spawned = [[0; 3]; 2]; // release, dock, free-body contact
        let mut reverse = [0; 2];
        let mut moving = 0;
        for tick in 0..240 * 120 {
            let previous = tank.ejecta.0;
            let parcels = tank.parcel;
            tank.step();
            for (a, b) in previous.into_iter().zip(tank.ejecta.0) {
                if a.area > 0.0 && b.area > 0.0 {
                    assert_eq!(a.area, b.area, "a live drop cannot be replaced");
                    assert!((a.y - b.y).abs() < 0.04 && (a.x - b.x).abs() < 0.04);
                    moving += usize::from((a.y - b.y).abs() > 0.002);
                } else if b.area > 0.0 {
                    let split = parcels.iter().zip(tank.parcel).enumerate().find(
                        |(slot, (before, after))| {
                            slot % 2 == b.end
                                && before.phase == Phase::Bud
                                && after.phase == Phase::Free
                        },
                    );
                    let kind = if let Some((_, (_, head))) = split {
                        if b.vy * DIRECTIONS[b.end] < 0.0 {
                            assert!(head.vy * b.vy < 0.0);
                            reverse[b.end] += 1;
                            eprintln!(
                                "reverse bead at {:.3}s end {}",
                                f64::from(tick + 1) * DT,
                                b.end
                            );
                        }
                        0
                    } else if parcels.iter().zip(tank.parcel).enumerate().any(
                        |(slot, (before, after))| {
                            slot % 2 != b.end
                                && before.phase == Phase::Dock
                                && after.phase == Phase::Dock
                                && before.dock.progress < 0.43
                                && after.dock.progress >= 0.43
                        },
                    ) {
                        1
                    } else {
                        assert!(
                            (b.y - from_end(b.end, 0.0)).abs() > 0.8,
                            "rim ejection without a recoil or arrival"
                        );
                        2
                    };
                    spawned[b.end][kind] += 1;
                    assert!((0.014..=0.04).contains(&b.area));
                    if tick < 24 * 120 {
                        eprintln!(
                            "drop at {:.2}s end {} kind {kind}",
                            f64::from(tick + 1) * DT,
                            b.end
                        );
                    }
                }
            }
        }
        eprintln!("ejections by end and kind: {spawned:?}");
        assert!(spawned.iter().all(|end| end[0] >= 2 && end[1] >= 2));
        assert!(reverse.into_iter().all(|n| n > 0));
        assert!(spawned.iter().map(|end| end[2]).sum::<usize>() >= 1);
        assert!(spawned.iter().flatten().sum::<usize>() <= 55 && moving > 480);
    }

    #[test]
    fn return_stretches_before_draining_and_recoils_at_both_ends() {
        for i in 0..2 {
            let receiver = 1 - i;
            let sign = DIRECTIONS[i];
            let mut tank = Tank::default();
            tank.parcel[i] = Parcel {
                phase: Phase::Free,
                area: 0.75,
                x: 0.16,
                y: from_end(receiver, 2.1),
                vy: sign * 0.48,
                heat: 0.65,
                adhesion: 0.55,
                ..Parcel::default()
            };
            // A separate launch also kicks the rim. Keep this witness to a
            // single return so that release can't pass the recoil assertion.
            let step_return = |tank: &mut Tank| {
                for pool in &mut tank.pool {
                    pool.readiness = 0.0;
                }
                tank.step();
            };
            for _ in 0..4 * 120 {
                if tank.parcel[i].phase == Phase::Dock {
                    break;
                }
                step_return(&mut tank);
            }
            let start = tank.parcel[i];
            assert_eq!(start.phase, Phase::Dock, "end {receiver}: no arrival");
            let (mut nose, mut pull, mut recoil) = (false, false, false);
            let start_shape = tank.shapes(WIDTH, HEIGHT).flows[2 + i];
            let [_, y, rx, ry] = start_shape.bounds.map(f64::from);
            let mut tail = sign * y - ry;
            let mut compressed = false;
            let mut peak_flux = 0.0_f64;
            for j in 0..5 * 120 {
                let previous = tank.parcel[i].area;
                step_return(&mut tank);
                let current = tank.parcel[i];
                let flux = (previous - current.area) / DT;
                if j == 0 {
                    assert!(
                        flux < 0.025,
                        "end {receiver}: mass drains at first contact ({flux})"
                    );
                }
                peak_flux = peak_flux.max(flux);
                if current.phase == Phase::Dock {
                    let shapes = tank.shapes(WIDTH, HEIGHT).flows;
                    let [_, y, width, height] = shapes[2 + i].bounds.map(f64::from);
                    let [_, neck_y, neck_width, neck_height] =
                        shapes[2 + PARCELS + i].bounds.map(f64::from);
                    let next_tail = sign * y - height;
                    assert!(
                        next_tail >= tail - 0.0015,
                        "end {receiver}: rear edge backs away ({tail:.4} to {next_tail:.4})"
                    );
                    tail = next_tail;
                    if current.area >= start.area * 0.85 {
                        assert!(
                            width >= 0.90 * rx && height <= 1.10 * ry,
                            "end {receiver}: the rounded body flattened during the pull"
                        );
                        nose |= neck_width >= 0.025
                            && sign * neck_y + neck_height > sign * y + height + 0.10
                            && sign * neck_y - neck_height > tail;
                    }
                }
                pull |= current.vy * sign > start.vy * sign * 1.30;
                compressed |= tank.pool[receiver].ripple.displacement > 0.045;
                recoil |= compressed && tank.pool[receiver].ripple.displacement < -0.025;
            }
            assert_eq!(tank.parcel[i].phase, Phase::Empty);
            assert!(
                nose && pull && recoil && peak_flux > 0.30,
                "end {receiver}: one-sided nose={nose}, pull={pull}, recoil={recoil}, flux={peak_flux}"
            );
        }
    }

    #[test]
    fn shorter_canvas_keeps_free_speed_and_finishes_the_return_earlier() {
        let run = |end: usize, height| {
            let sign = DIRECTIONS[end];
            let receiver = 1 - end;
            let mut timeline = Timeline::default();
            for pool in &mut timeline.tank.pool {
                pool.readiness = -10.0;
            }
            let area = 0.46;
            timeline.tank.pool[end].area -= area;
            timeline.tank.parcel[end] = Parcel {
                phase: Phase::Free,
                area,
                y: from_end(end, 3.55),
                vy: sign * 0.54,
                heat: 0.65,
                adhesion: 0.41,
                ..Parcel::default()
            };
            let mut last_y = 0.0;
            let mut start_y = 0.0;
            let mut speed = 0.0;
            let mut arrival = None;
            let pool_area = timeline.tank.pool[receiver].area;
            for tick in 0..16 * 120 {
                let seconds = (f64::from(tick) + 1e-8) * DT;
                let frame = timeline.sample(seconds, WIDTH, height);
                let [_, y, _, ry] = frame.flows[2 + end].bounds.map(f64::from);
                let y = sign * y;
                let p = timeline.tank.parcel[end];
                if tick == 0 {
                    start_y = y;
                } else if p.phase != Phase::Empty {
                    assert!(
                        (-1e-6..0.025).contains(&(y - last_y)),
                        "height {height}, end {end}, {seconds:.3}s, {:?}: {last_y:.4} -> {y:.4}",
                        p.phase
                    );
                }
                if tick == 48 {
                    assert_eq!(p.phase, Phase::Free);
                    speed = (y - start_y) / (48.0 * DT);
                }
                if p.phase == Phase::Dock && arrival.is_none() {
                    let [_, center, _, radius] = frame.flows[receiver].bounds.map(f64::from);
                    let gap = sign * center - radius - y - ry;
                    arrival = Some((seconds, gap, (y - last_y) / DT));
                    assert_eq!(
                        p.area, area,
                        "the first docking frame starts draining early"
                    );
                }
                if p.phase == Phase::Dock && p.dock.progress == DT / p.dock.duration {
                    let (_, _, incoming) = arrival.unwrap();
                    assert!(
                        ((y - last_y) / DT - incoming).abs() < 0.04,
                        "height {height}, end {end}: speed jump at docking"
                    );
                }
                if p.phase == Phase::Empty {
                    assert!((timeline.tank.pool[receiver].area - pool_area - area).abs() < 1e-9);
                    return (speed, arrival.unwrap(), seconds);
                }
                last_y = y;
            }
            panic!("height {height}, end {end}: return did not finish");
        };
        for end in 0..2 {
            let (tall_speed, (tall_dock, tall_gap, _), tall_finish) = run(end, HEIGHT);
            let (short_speed, (short_dock, short_gap, _), short_finish) = run(end, COMPACT_HEIGHT);
            eprintln!(
                "end {end}: speed {tall_speed:.3} / {short_speed:.3}, dock {tall_dock:.2} / {short_dock:.2}s, finish {tall_finish:.2} / {short_finish:.2}s, gap {tall_gap:.3} / {short_gap:.3}"
            );
            assert!((short_speed / tall_speed - 1.0).abs() < 0.06);
            assert!(short_dock + 1.0 < tall_dock && short_finish + 1.0 < tall_finish);
            assert!((short_gap - tall_gap).abs() < 0.04 && short_gap > 0.1);
        }
    }

    #[test]
    fn ordinary_drift_is_slower_without_losing_the_fast_drops() {
        let mut tank = Tank::default();
        let (mut distance, mut samples, mut fast, mut fastest_small) = (0.0, 0, 0, 0.0_f64);
        let (mut large_speed, mut large_samples) = (0.0, 0);
        for _ in 0..120 * 240 {
            tank.step();
            for p in tank.parcel.into_iter().filter(|p| p.phase == Phase::Free) {
                let speed = p.vy.abs();
                distance += speed;
                samples += 1;
                fast += usize::from(speed > 0.89);
                if p.area < 0.33 {
                    fastest_small = fastest_small.max(speed);
                }
                if p.area > 0.66 {
                    large_speed += speed;
                    large_samples += 1;
                }
            }
        }
        let average = distance / samples as f64;
        let large = large_speed / large_samples as f64;
        let fast_share = fast as f64 / samples as f64;
        eprintln!(
            "free travel: mean {average:.3}, large {large:.3}, small peak {fastest_small:.3}, fast share {fast_share:.3}"
        );
        assert!(
            (0.48..=0.63).contains(&average),
            "ordinary drift {average:.3}"
        );
        assert!(
            large < 0.60 && large_samples > 1200,
            "large drift {large:.3}"
        );
        assert!(
            fastest_small > 0.95 && fast_share < 0.16,
            "need brief faster passes, not a faster tank"
        );
    }

    #[test]
    fn a_bigger_pair_gets_a_wider_bridge_and_more_reach() {
        let source = 0.58_f64;
        let head = 0.36_f64;
        let small_radius = draw_radius(source, head.sqrt());
        let small_reach = reach_bonus(source, head);
        for (a, b) in [(source * 1.6, head), (source, head * 1.6)] {
            assert!(draw_radius(a, b.sqrt()) > small_radius);
            assert!(reach_bonus(a, b) > small_reach);
        }
        let large = reach_bonus(source * 1.6, head * 1.6);
        assert!(large > small_reach + 0.15);

        for (end, sign) in DIRECTIONS.into_iter().enumerate() {
            for (target, draw_reach) in [(0.48, 1.50), (1.05, 1.30), (1.05, 2.50)] {
                let parcel = Parcel {
                    target,
                    draw_reach,
                    adhesion: 0.60,
                    neck_reach: 0.84,
                    ..Parcel::default()
                };
                let mut last = 0.0;
                for index in 1..=680 {
                    let distance = f64::from(index) * 0.01;
                    let y = parcel.presentation_y(end, from_end(end, distance));
                    let displayed = sign * (y - from_end(end, 0.0));
                    assert!(
                        displayed > last + 0.0005,
                        "warp reverses or stalls the head"
                    );
                    last = displayed;
                    if distance >= 6.48 {
                        assert!((displayed - distance).abs() < 1e-12);
                    }
                }
            }
        }
    }

    #[test]
    fn the_heaviest_draws_are_still_attached_near_the_middle_at_both_ends() {
        let mut tank = Tank::default();
        let mut best = [(0.0_f64, 0.0_f64, 0.0_f64); 2];
        let mut extra = [0.0_f64; 2];
        let mut max_error = 0.0_f64;
        let mut small = 0.0_f64;
        for tick in 1..=240 * 120 {
            let before = tank.parcel;
            tank.step();
            for (slot, p) in tank.parcel.into_iter().enumerate() {
                let end = slot % 2;
                let old = before[slot];
                if p.phase == Phase::Bud
                    && let Some(speed) = old.extension_speed
                {
                    let step = (p.presentation_y(end, p.y) - old.presentation_y(end, old.y)).abs();
                    max_error = max_error.max((step / DT - speed).abs() / speed);
                    assert_eq!(p.area, old.area, "an extended draw creates wax");
                    extra[end] += DT;
                }

                if p.phase != Phase::Free
                    || p.split.is_none()
                    || p.recoil >= PINCH_SETTLE
                    || p.recoil + DT / RECOIL_TIME < PINCH_SETTLE
                {
                    continue;
                }
                let frame = tank.shapes(WIDTH, HEIGHT);
                assert!(frame.flows[TETHER_START + slot].bounds[2] > 0.0);
                assert_eq!(frame.flows[SOURCE_HALF_START + slot], Flow::default());
                let progress = DIRECTIONS[end]
                    * (f64::from(frame.flows[2 + slot].bounds[1]) - from_end(end, 0.0))
                    / HEIGHT;
                if p.target < 0.5 {
                    small = small.max(progress);
                } else if progress > best[end].0 {
                    best[end] = (progress, f64::from(tick) * DT, p.target);
                }
            }
        }
        eprintln!("long draws (canvas fraction, seconds, target): {best:?}; small max {small:.3}");
        assert!(
            best.iter()
                .all(|(fraction, _, _)| (0.47..=0.55).contains(fraction))
        );
        eprintln!("extra attached travel {extra:?} seconds; max pace change {max_error:.4}");
        assert!(extra.into_iter().all(|seconds| seconds > 3.0) && max_error < 0.04);
        assert!(small < 0.40);
    }

    #[test]
    fn a_snap_kicks_the_head_outward_and_its_shape_bounces_back() {
        let mut tank = Tank::default();
        let mut extremes = [[0.0_f64; 3]; 2];
        for _ in 0..10 * 120 {
            tank.step();
            let published = tank.shapes(WIDTH, HEIGHT);
            for end in 0..2 {
                let parcel = tank.parcel[end];
                if parcel.split.is_none() {
                    continue;
                }
                let [_, y, rx, ry] = published.flows[2 + end].bounds.map(f64::from);
                let [bx, by] = parcel.extents();
                let ordinary = parcel.presentation_y(end, parcel.y);
                assert!(
                    (rx * ry - bx * by).abs() < 1e-7,
                    "bounce changes projected area"
                );
                let kick = DIRECTIONS[end] * (y - ordinary);
                let shape = 1.0 + f64::from(published.head_strain[end]);
                let mut no_return = parcel;
                no_return.neck_area = parcel.split.unwrap().area;
                assert_eq!(no_return.snap_response(), [0.0, 0.0]);
                if tank.parcel[end].recoil <= PINCH_SETTLE || tank.parcel[end].recoil > 0.95 {
                    assert!(
                        kick.abs() < 1e-6 && (shape - 1.0).abs() < 1e-6,
                        "head moves outside the snap pulse"
                    );
                }
                let [forward, stretch, squash] = &mut extremes[end];
                *forward = forward.max(kick);
                *stretch = stretch.max(shape - 1.0);
                *squash = squash.max(1.0 - shape);
            }
        }
        eprintln!("snap [kick, stretch, squash] at each rim: {extremes:?}");
        for [forward, stretch, squash] in extremes {
            assert!(forward > 0.065);
            assert!(stretch > 0.06 && squash > 0.035);
        }
    }

    #[test]
    fn departing_head_stays_round_then_grows_as_the_tail_comes_back() {
        for end in 0..2 {
            let mut tank = Tank::default();
            let sign = DIRECTIONS[end] as f32;
            let root = if end == 0 { 0.0 } else { HEIGHT as f32 };
            let head = 2 + end;
            let neck = head + PARCELS;
            let mut biggest_head = 0.0_f32;
            let mut before_cut = None;
            let mut before = None;
            let mut detached = None;
            let mut recovered = false;
            let mut peak_speed = 0.0_f64;
            for _ in 0..10 * 120 {
                tank.step();
                let p = tank.parcel[end];
                let shapes = tank.shapes(WIDTH, HEIGHT);
                let [_, y, rx, ry] = shapes.flows[head].bounds;
                let [_, tail_y, tx, ty] = shapes.flows[neck].bounds;
                let strain = shapes.head_strain[end];
                let head_area = rx * ry;
                if p.phase == Phase::Bud && p.area > p.target * 0.6 {
                    assert!(
                        (ry - rx).abs() <= rx * 0.01 && strain == 0.0,
                        "end {end}: the head stretches instead of putting its length into the tail"
                    );
                    biggest_head = biggest_head.max(head_area);
                    before = Some((y, head_area));
                } else if p.phase == Phase::Free {
                    let (at_release, small_head) = before.expect("observed late attached head");
                    assert!(
                        small_head < biggest_head * 0.95,
                        "end {end}: no late draw into the tail"
                    );
                    if p.recoil <= PINCH_SETTLE {
                        assert_eq!(rx, ry, "the attached head elongates at the cut");
                        assert_eq!(strain, 0.0);
                        assert_eq!(p.neck_area, p.split.unwrap().area);
                        before_cut = Some(rx);
                    } else if p.recoil < PINCH_SETTLE + 0.045 {
                        assert!(
                            rx < before_cut.unwrap() * 1.04,
                            "end {end}: the head pops wide at the cut"
                        );
                    }
                    if tx > 0.0 && sign * (tail_y - root) - ty > 0.55 && ty > ry * 0.25 {
                        detached.get_or_insert((head_area, p.vy.abs()));
                    }
                    if detached.is_some() {
                        peak_speed = peak_speed.max(p.vy.abs());
                    }
                    // Optical retirement can precede the last transfer of
                    // wax, once the remaining tail is entirely inside the head.
                    if sign * (y - at_release) > 0.28 && p.neck_area == 0.0 {
                        assert_eq!(tx, 0.0, "a spent tail is still published");
                        let (small, speed) =
                            detached.expect("visible recoiling tail after separation");
                        assert!(
                            head_area > small * 1.08,
                            "end {end}: head did not recover tail wax"
                        );
                        assert!(
                            rx.min(ry) > before_cut.unwrap() * 1.12,
                            "end {end}: head didn't grow in both axes"
                        );
                        assert!(
                            peak_speed > speed + 0.02,
                            "end {end}: tail did not kick the head onward ({speed:.3} → {peak_speed:.3})"
                        );
                        eprintln!(
                            "end {end}: peak radius {:.3} → {:.3} at the cut → {rx:.3} × {ry:.3} after return",
                            biggest_head.sqrt(),
                            before_cut.unwrap()
                        );
                        recovered = true;
                        break;
                    }
                }
            }
            assert!(detached.is_some(), "end {end}: no recoiling tail");
            assert!(recovered, "end {end}: the tail never finished recoiling");
        }
    }

    #[test]
    fn both_pools_sometimes_feed_a_long_tether_before_release() {
        let mut tank = Tank::default();
        let mut drawing = [0; PARCELS];
        let mut long = [Vec::new(), Vec::new()];
        let mut short = [Vec::new(), Vec::new()];
        let mut ranges = [(f64::INFINITY, 0.0_f64, f64::INFINITY, 0.0_f64); 2];
        for _ in 0..120 * 240 {
            let before = tank.parcel;
            tank.step();
            for (slot, (past, p)) in before.into_iter().zip(tank.parcel).enumerate() {
                let i = slot % 2;
                if p.phase == Phase::Bud {
                    drawing[slot] += 1;
                } else if past.phase == Phase::Bud && p.phase == Phase::Free {
                    let extension = (p.y - from_end(i, 0.24)).abs();
                    let event = (drawing[slot] as f64 * DT, p.area);
                    if slot < 2 {
                        if extension > 1.95 {
                            long[i].push(event);
                        } else if extension < 1.53 {
                            short[i].push(event);
                        }
                    }
                    let (min, max, slow, fast) = &mut ranges[i];
                    *min = min.min(p.area);
                    *max = max.max(p.area);
                    let average = extension / event.0;
                    *slow = slow.min(average);
                    *fast = fast.max(average);
                    drawing[slot] = 0;
                }
            }
        }
        for (min, max, slow, fast) in ranges {
            assert!(min < 0.24 && max > 0.68 && fast > slow * 1.5);
        }
        for i in 0..2 {
            assert!(
                !long[i].is_empty() && !short[i].is_empty(),
                "end {i}: long {:?}, short {:?}",
                long[i],
                short[i]
            );
            let average = |events: &[(f64, f64)]| {
                let n = events.len() as f64;
                (
                    events.iter().map(|p| p.0).sum::<f64>() / n,
                    events.iter().map(|p| p.1).sum::<f64>() / n,
                )
            };
            let (long_time, long_mass) = average(&long[i]);
            let (short_time, short_mass) = average(&short[i]);
            assert!(
                long_time > short_time + 0.45 && long_mass > short_mass + 0.04,
                "end {i} long ({long_time:.2}s, {long_mass:.2}), short ({short_time:.2}s, {short_mass:.2})"
            );
        }
    }

    #[test]
    fn wax_is_conserved_and_all_parcels_cross_dock_and_recur() {
        let mut tank = Tank::default();
        let initial: f64 = tank.pool.iter().map(|p| p.area).sum();
        let mut prior = [Phase::Empty; PARCELS];
        let mut transitions = [[0; 3]; PARCELS];
        let mut side_by_side = 0;
        let mut free_counts = [0; PARCELS + 1];
        let mut largest_area = 0.0_f64;
        let mut large_releases = 0;
        for _ in 0..120 * 240 {
            tank.step();
            let wax = tank.pool.iter().map(|p| p.area).sum::<f64>()
                + tank.parcel.iter().map(|p| p.area).sum::<f64>()
                + tank.ejecta.0.iter().map(|p| p.area).sum::<f64>();
            assert!((wax - initial).abs() < 1e-8);
            let mut free = 0;
            for (i, p) in tank.parcel.into_iter().enumerate() {
                assert!(p.y.is_finite() && p.x.is_finite());
                assert!(p.area >= 0.0 && tank.pool[i % 2].area >= MIN_POOL);
                if p.phase == Phase::Free {
                    free += 1;
                    largest_area = largest_area.max(p.area);
                }
                if p.phase != prior[i] {
                    match (prior[i], p.phase) {
                        (Phase::Empty, Phase::Bud) => transitions[i][0] += 1,
                        (Phase::Bud, Phase::Free) => {
                            transitions[i][1] += 1;
                            large_releases += usize::from(p.area > 0.78);
                        }
                        (Phase::Free, Phase::Dock) => transitions[i][2] += 1,
                        (Phase::Dock, Phase::Empty) => {}
                        pair => panic!("invalid parcel transition {pair:?}"),
                    }
                    prior[i] = p.phase;
                }
            }
            free_counts[free] += 1;
            for end in 0..2 {
                assert!(
                    tank.parcel[end].phase != Phase::Bud
                        || tank.parcel[end + 2].phase != Phase::Bud
                );
            }
            let [a, b, ..] = tank.parcel;
            if a.phase == Phase::Free
                && b.phase == Phase::Free
                && (a.y - b.y).abs() < 0.85
                && a.vy > 0.0
                && b.vy < 0.0
            {
                side_by_side += 1;
            }
        }
        eprintln!(
            "transitions {transitions:?}, free counts {free_counts:?}, largest {largest_area:.2}, large releases {large_releases}"
        );
        assert!(transitions[..2].iter().flatten().all(|&n| n >= 8));
        assert!(transitions[2..].iter().flatten().all(|&n| n >= 3));
        assert!(
            free_counts[3] + free_counts[4] > 120,
            "three-way circulation must last, not just flash for a tick"
        );
        assert!(large_releases >= 3 && largest_area > 0.80);
        assert!(
            side_by_side > 120,
            "both directions must be visible passing in the same tank"
        );
    }

    #[test]
    fn contact_changes_both_parcels_and_release_rebounds_then_settles() {
        let mut tank = Tank::default();
        let make = |x, vy, side| Parcel {
            phase: Phase::Free,
            area: 0.55,
            x,
            y: 4.0,
            vy,
            side,
            ..Parcel::default()
        };
        // Exercise a non-primary slot against a larger parcel too.
        tank.parcel[0] = make(-0.25, 0.72, -1.0);
        tank.parcel[3] = Parcel {
            area: 0.23,
            ..make(0.25, -0.72, 1.0)
        };
        assert!(tank.interact() > 0.0);
        let [a, _, _, b] = tank.parcel;
        assert!(a.vx < 0.0 && b.vx > 0.0 && a.vy < 0.72 && b.vy > -0.72);
        assert!((a.area * a.vx + b.area * b.vx).abs() < 1e-12);
        assert!(a.strain.velocity > 0.0 && b.strain.velocity > 0.0);
        let mut s = Spring {
            displacement: 0.42,
            velocity: -2.05,
        };
        let mut low = 0.0_f64;
        for _ in 0..600 {
            s.step(0.0);
            low = low.min(s.displacement);
        }
        assert!(low < -0.20 && s.displacement.abs() < 0.004);
    }

    #[test]
    fn fixed_height_matches_direct_seek_and_rewind() {
        for height in [0.025, 2.5, COMPACT_HEIGHT, 4.3, HEIGHT] {
            let mut live = Timeline::default();
            for frame in 0..600 {
                live.sample(f64::from(frame) / 30.0, 1.15, height);
            }
            for time in [20.005, 0.0, 7.31, 86.7] {
                assert_eq!(
                    live.sample(time, WIDTH, height),
                    Timeline::default().sample(time, WIDTH, height)
                );
            }
        }
    }

    #[test]
    fn compact_and_small_canvases_conserve_wax_and_complete_normal_returns() {
        for height in [0.025, 2.5, COMPACT_HEIGHT, 4.3] {
            let mut tank = Tank {
                flight: HeightMap::for_flight(height),
                ..Tank::default()
            };
            let total = tank.pool.iter().map(|p| p.area).sum::<f64>();
            let mut returns = [0; PARCELS];
            let map = HeightMap::new(height);
            for _ in 0..120 * 240 {
                let before = tank.parcel;
                tank.step();
                let wax = tank.pool.iter().map(|p| p.area).sum::<f64>()
                    + tank.parcel.iter().map(|p| p.area).sum::<f64>()
                    + tank.ejecta.0.iter().map(|p| p.area).sum::<f64>();
                assert!((wax - total).abs() < 1e-8);
                for (slot, (old, new)) in before.into_iter().zip(tank.parcel).enumerate() {
                    assert!(new.y.is_finite() && new.vy.is_finite() && new.area >= 0.0);
                    match (old.phase, new.phase) {
                        (Phase::Empty, Phase::Bud)
                        | (Phase::Bud, Phase::Free)
                        | (Phase::Free, Phase::Dock) => {}
                        (Phase::Dock, Phase::Empty) => returns[slot] += 1,
                        (Phase::Dock, Phase::Dock) => {
                            let end = slot % 2;
                            let dy = map.project(new.presentation_y(end, new.y))
                                - map.project(old.presentation_y(end, old.y));
                            assert!(
                                (-1e-8..0.025).contains(&(DIRECTIONS[end] * dy)),
                                "{height}, slot {slot}: docking moved {dy}"
                            );
                        }
                        (a, b) => assert_eq!(a, b, "height {height}, slot {slot}"),
                    }
                }
            }
            eprintln!("height {height}: completed returns {returns:?}");
            assert!(returns.into_iter().all(|n| n >= 3));
        }
    }

    #[test]
    fn released_heads_cross_the_short_canvas_at_the_displayed_speed() {
        for height in [1120.0 / 320.0, COMPACT_HEIGHT, 4.3] {
            let mut live = Timeline::default();
            let mut positions = [[0.0; 8]; PARCELS];
            let mut lifted = [0; 2];
            let mut knees = [0; 2];
            let mut worst = (0.0, 0, 0, 0.0, 0.0);
            let mut error = 0.0_f64;
            for tick in 0..120 * 240 {
                let before = live.tank.parcel;
                let frame = live.sample((tick as f64 + 1e-8) * DT, WIDTH, height);
                for (slot, p) in live.tank.parcel.into_iter().enumerate() {
                    let end = slot % 2;
                    let y = f64::from(frame.flows[2 + slot].bounds[1]) * 320.0;
                    let history = &mut positions[slot];
                    let old = before[slot];
                    let after_snap = PINCH_SETTLE + (KICK_HOLD + 8.0 * DT) / RECOIL_TIME;
                    if old.phase == Phase::Free && p.recoil >= after_snap {
                        // Overlapping 30 Hz windows include every phase of the
                        // solver tick, even if the next launch moves in time.
                        let previous = history[4] - history[0];
                        let current = y - history[4];
                        let change = (current - previous).abs();
                        if change > worst.0 {
                            worst = (change, tick, slot, previous, current);
                        }
                        if old.neck_area == 0.0 {
                            let shown = p.presentation_y(end, p.y);
                            lifted[end] += usize::from((shown - p.y).abs() > 0.1);
                            let prior = old.presentation_y(end, old.y);
                            for knee in [EDGE, HEIGHT - EDGE] {
                                knees[end] += usize::from((prior - knee) * (shown - knee) <= 0.0);
                            }
                            error = error.max((y - history[7] - p.vy * DT * 320.0).abs());
                        }
                    }
                    history.rotate_left(1);
                    history[7] = y;
                }
            }
            eprintln!(
                "{height}: lifted ticks {lifted:?}, crossings {knees:?}, largest 30 Hz change \
                 (px, tick, slot, before, after) {worst:?}, cruise error {error}"
            );
            assert!(lifted.into_iter().all(|n| n > 0) && knees.into_iter().all(|n| n > 0));
            assert!(worst.0 < 2.0 && error < 0.001);
        }
    }

    #[test]
    fn docking_resize_carries_the_incoming_speed_through_the_remaining_pull() {
        let small = 800.0 / 320.0;
        for (from, to) in [
            (COMPACT_HEIGHT, HEIGHT),
            (HEIGHT, COMPACT_HEIGHT),
            (COMPACT_HEIGHT, small),
            (small, COMPACT_HEIGHT),
            (2.0, small),
            (small, 2.0),
            (2.0, 641.0 / 320.0),
            (641.0 / 320.0, 2.0),
        ] {
            for (end, sign) in DIRECTIONS.into_iter().enumerate() {
                let mut live = Timeline::default();
                let time = |tick: usize| (tick as f64 + 1e-8) * DT;
                let center =
                    |frame: WaxFrame| sign * f64::from(frame.flows[2 + end].bounds[1]) * 320.0;
                let mut last = 0.0;
                let arrival = (1..30 * 120)
                    .find(|&tick| {
                        let y = center(live.sample(time(tick), WIDTH, from));
                        if live.tank.parcel[end].phase == Phase::Dock {
                            return true;
                        }
                        last = y;
                        false
                    })
                    .unwrap();
                let incoming = (center(live.sample(time(arrival), WIDTH, from)) - last) / DT;
                let mut control = live.clone();
                let finish = (1..4 * 120)
                    .find(|step| {
                        control.sample(time(arrival + step), WIDTH, from);
                        control.tank.parcel[end].phase == Phase::Empty
                    })
                    .unwrap();
                for repeated in [false, true] {
                    let mut pull = live.clone();
                    let mut speed = incoming;
                    let mut height = from;
                    let mut peak = 0.0_f64;
                    let mut change = 0.0_f64;
                    for step in 0..4 * 120 {
                        let now = time(arrival + step);
                        if step == 0 || (repeated && step % 24 == 0) {
                            height = if height == from { to } else { from };
                            let pose = pull.tank.shapes(WIDTH, height);
                            assert_eq!(pull.sample(now, WIDTH, height), pose);
                        }
                        let start = center(pull.sample(now, WIDTH, height));
                        let next = center(pull.sample(time(arrival + step + 1), WIDTH, height));
                        if pull.tank.parcel[end].phase == Phase::Empty {
                            assert_eq!(step + 1, finish);
                            break;
                        }
                        let velocity = (next - start) / DT;
                        assert!(velocity >= 0.0);
                        peak = peak.max(velocity);
                        change = change.max((velocity - speed).abs());
                        speed = velocity;
                    }
                    eprintln!(
                        "{from} to {to}, end {end}, dock {:.5}, repeated {repeated}, \
                         peak {peak:.2} px/s, max tick change {change:.2} px/s",
                        time(arrival)
                    );
                    assert_eq!(pull.tank.parcel[end].phase, Phase::Empty);
                    assert!(peak < 700.0 && change < 8.0);
                }
            }
        }
    }

    #[test]
    fn live_resize_keeps_the_pose_at_the_resize_tick() {
        for (from, to) in [(HEIGHT, COMPACT_HEIGHT), (COMPACT_HEIGHT, HEIGHT)] {
            let mut live = Timeline::default();
            let time = (8.0 * 120.0 + 1e-8) * DT;
            live.sample(time, WIDTH, from);
            let pose = live.tank.shapes(WIDTH, to);
            let mut control = live.clone();
            assert_eq!(live.sample(time, WIDTH, to), pose);
            assert_ne!(
                control.sample(time + 0.075, WIDTH, from),
                live.sample(time + 0.075, WIDTH, from)
            );
            // A subsequent rewind, unlike a resize, starts from the seed.
            assert_eq!(
                live.sample(3.001, WIDTH, to),
                Timeline::default().sample(3.001, WIDTH, to)
            );
        }
    }
}
